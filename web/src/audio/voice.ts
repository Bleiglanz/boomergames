/**
 * Opt-in 1-on-1 WebRTC Table Voice Chat manager (zero external packages, zero cookies).
 *
 * - Strictly opt-in: both seated humans must enable Voice before a peer connection starts.
 * - Deterministic offerer role: Seat 1 (`seatIndex === 0`) always creates the SDP Offer;
 *   Seat 2 (`seatIndex === 1`) always answers, preventing WebRTC glare.
 * - Fetches `/api/voice/ice` (public STUN by default, or Cloudflare Calls TURN when configured).
 * - Automatically cleans up microphone tracks & peer connections on table leave or disconnect.
 */

import type { OnlineSession, VoiceSignalDto } from "../online/session.js";

export type VoiceConnectionPhase =
  | "off"
  | "waiting_peer"
  | "connecting"
  | "connected"
  | "error";

export interface VoiceUiState {
  readonly supported: boolean;
  readonly eligible: boolean;
  readonly myOptIn: boolean;
  readonly peerOptIn: boolean;
  readonly micMuted: boolean;
  readonly phase: VoiceConnectionPhase;
  readonly localSpeaking: boolean;
  readonly remoteSpeaking: boolean;
  readonly localName: string | null;
  readonly peerName: string | null;
  readonly errorText: string | null;
}

interface IceConfigResponse {
  readonly iceServers?: RTCIceServer[];
  readonly relayOnly?: boolean;
}

const DEFAULT_ICE_SERVERS: RTCIceServer[] = [
  { urls: ["stun:stun.cloudflare.com:3478", "stun:stun.l.google.com:19302"] },
];

export class VoiceManager {
  private readonly session: OnlineSession;
  private readonly listeners = new Set<() => void>();
  private readonly onActiveChange: (active: boolean) => void;

  private pc: RTCPeerConnection | null = null;
  private localStream: MediaStream | null = null;
  private remoteAudio: HTMLAudioElement | null = null;
  private audioCtx: AudioContext | null = null;
  private localAnalyser: AnalyserNode | null = null;
  private remoteAnalyser: AnalyserNode | null = null;
  private meterTimer: number | null = null;
  private pendingIce: RTCIceCandidateInit[] = [];

  private activeTableId: string | null = null;
  private activePeerId: string | null = null;
  private micMuted = false;
  private masterMuted = false;
  private masterVolume = 0.75;
  private localSpeaking = false;
  private remoteSpeaking = false;
  private errorText: string | null = null;
  private pcState: RTCPeerConnectionState = "new";
  private connecting = false;

  public constructor(
    session: OnlineSession,
    masterMuted: boolean,
    masterVolume: number,
    onActiveChange: (active: boolean) => void,
  ) {
    this.session = session;
    this.masterMuted = masterMuted;
    this.masterVolume = masterVolume;
    this.onActiveChange = onActiveChange;

    this.session.subscribe(() => {
      this.reconcileWithTable();
    });
    this.session.subscribeVoiceSignals((sig) => {
      void this.handleSignal(sig);
    });
  }

  public subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => {
      this.listeners.delete(fn);
    };
  }

  public setOutputLevel(muted: boolean, volume: number): void {
    this.masterMuted = muted;
    this.masterVolume = Math.max(0, Math.min(1, volume));
    if (this.remoteAudio !== null) {
      this.remoteAudio.muted = this.masterMuted;
      this.remoteAudio.volume = this.masterVolume;
    }
  }

  public isSupported(): boolean {
    return (
      typeof window !== "undefined" &&
      typeof RTCPeerConnection !== "undefined" &&
      typeof navigator !== "undefined" &&
      navigator.mediaDevices !== undefined &&
      typeof navigator.mediaDevices.getUserMedia === "function"
    );
  }

  public getState(): VoiceUiState {
    const { eligible, mySeatIdx, localName, peerName, voiceFlags } = this.inspectTable();
    const myOptIn = mySeatIdx !== -1 && (voiceFlags[mySeatIdx] ?? false);
    const peerOptIn = mySeatIdx !== -1 && (voiceFlags[1 - mySeatIdx] ?? false);

    let phase: VoiceConnectionPhase = "off";
    if (this.errorText !== null && !myOptIn) {
      phase = "error";
    } else if (myOptIn && !peerOptIn) {
      phase = "waiting_peer";
    } else if (myOptIn && peerOptIn) {
      if (this.pcState === "connected") {
        phase = "connected";
      } else if (this.pcState === "failed") {
        phase = "error";
      } else {
        phase = "connecting";
      }
    }

    return {
      supported: this.isSupported(),
      eligible,
      myOptIn,
      peerOptIn,
      micMuted: this.micMuted,
      phase,
      localSpeaking: this.localSpeaking && !this.micMuted,
      remoteSpeaking: this.remoteSpeaking,
      localName,
      peerName,
      errorText: this.errorText,
    };
  }

  public async toggleVoice(): Promise<void> {
    const { eligible, mySeatIdx, voiceFlags } = this.inspectTable();
    if (!eligible || mySeatIdx === -1) {
      return;
    }
    const currentlyOn = voiceFlags[mySeatIdx] ?? false;
    if (currentlyOn) {
      this.errorText = null;
      this.teardownAll();
      this.session.setVoice(false);
      this.notify();
      return;
    }

    if (!this.isSupported()) {
      this.errorText = "WebRTC audio is unavailable in this browser or requires HTTPS.";
      this.notify();
      return;
    }

    this.errorText = null;
    // Prepare/unlock remote playback & AudioContext synchronously inside the tap gesture
    // so iPadOS/Android browsers never block incoming peer audio once WebRTC connects.
    this.unlockPlaybackInGesture();
    try {
      await this.ensureLocalMic();
      this.session.setVoice(true);
    } catch (err) {
      this.teardownAll();
      this.errorText = formatMicError(err);
    }
    this.notify();
  }

  public toggleMicMute(): void {
    this.micMuted = !this.micMuted;
    if (this.localStream !== null) {
      for (const track of this.localStream.getAudioTracks()) {
        track.enabled = !this.micMuted;
      }
    }
    this.notify();
  }

  public stop(): void {
    const { mySeatIdx, voiceFlags } = this.inspectTable();
    if (mySeatIdx !== -1 && (voiceFlags[mySeatIdx] ?? false)) {
      this.session.setVoice(false);
    }
    this.teardownAll();
    this.notify();
  }

  private inspectTable(): {
    readonly tableId: string | null;
    readonly eligible: boolean;
    readonly mySeatIdx: -1 | 0 | 1;
    readonly peerId: string | null;
    readonly localName: string | null;
    readonly peerName: string | null;
    readonly voiceFlags: readonly [boolean, boolean];
  } {
    const st = this.session.state;
    const table = st.activeTable;
    const me = st.me;
    if (table === null || me === null) {
      return {
        tableId: null,
        eligible: false,
        mySeatIdx: -1,
        peerId: null,
        localName: null,
        peerName: null,
        voiceFlags: [false, false],
      };
    }
    let mySeatIdx: -1 | 0 | 1 = -1;
    if (table.seats[0]?.id === me.id) {
      mySeatIdx = 0;
    } else if (table.seats[1]?.id === me.id) {
      mySeatIdx = 1;
    }
    const myOcc = mySeatIdx === -1 ? null : (table.seats[mySeatIdx] ?? null);
    const otherOcc = mySeatIdx === -1 ? null : (table.seats[1 - mySeatIdx] ?? null);
    const hasBot = Boolean(table.seats[0]?.bot) || Boolean(table.seats[1]?.bot);
    const eligible = mySeatIdx !== -1 && !hasBot;
    const peerId = otherOcc !== null && !otherOcc.bot ? otherOcc.id : null;
    const voiceFlags: readonly [boolean, boolean] = table.voice ?? [false, false];
    return {
      tableId: table.id,
      eligible,
      mySeatIdx,
      peerId,
      localName: myOcc?.name ?? me.name,
      peerName: otherOcc !== null && !otherOcc.bot ? otherOcc.name : null,
      voiceFlags,
    };
  }

  private reconcileWithTable(): void {
    const { tableId, eligible, mySeatIdx, peerId, voiceFlags } = this.inspectTable();
    const myOptIn = mySeatIdx !== -1 && (voiceFlags[mySeatIdx] ?? false);
    const peerOptIn = mySeatIdx !== -1 && (voiceFlags[1 - mySeatIdx] ?? false);

    if (!eligible || tableId === null || !myOptIn) {
      if (this.pc !== null || this.localStream !== null) {
        this.teardownAll();
      }
      this.activeTableId = tableId;
      this.activePeerId = peerId;
      this.notify();
      return;
    }

    // Table or opponent changed -> reset peer connection cleanly.
    if (tableId !== this.activeTableId || peerId !== this.activePeerId) {
      this.teardownPeerConnection();
      this.activeTableId = tableId;
      this.activePeerId = peerId;
    }

    if (peerOptIn && peerId !== null) {
      if (this.pc === null && !this.connecting) {
        void this.startPeerConnection(mySeatIdx === 0);
      }
    } else if (this.pc !== null) {
      this.teardownPeerConnection();
    }

    this.notify();
  }

  private async ensureLocalMic(): Promise<MediaStream> {
    if (this.localStream !== null) {
      return this.localStream;
    }
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
        video: false,
      });
    } catch (err) {
      const name = err instanceof Error ? err.name : "";
      if (name === "OverconstrainedError" || name === "TypeError") {
        // Fallback for older mobile/tablet browsers that reject detailed audio constraints.
        stream = await navigator.mediaDevices.getUserMedia({ audio: true, video: false });
      } else {
        throw err;
      }
    }
    for (const track of stream.getAudioTracks()) {
      track.enabled = !this.micMuted;
    }
    this.localStream = stream;
    this.attachLocalMeter(stream);
    return stream;
  }

  private unlockPlaybackInGesture(): void {
    const ctx = this.ensureAudioCtx();
    if (ctx !== null && ctx.state === "suspended") {
      void ctx.resume().catch(() => {});
    }
    if (this.remoteAudio === null) {
      const audio = document.createElement("audio");
      audio.autoplay = true;
      audio.setAttribute("playsinline", "");
      audio.muted = this.masterMuted;
      audio.volume = this.masterVolume;
      this.remoteAudio = audio;
    }
  }

  private async fetchIceConfig(): Promise<RTCConfiguration> {
    try {
      const resp = await fetch("/api/voice/ice", { cache: "no-store" });
      if (resp.ok) {
        const data = (await resp.json()) as IceConfigResponse;
        const iceServers =
          Array.isArray(data.iceServers) && data.iceServers.length > 0
            ? data.iceServers
            : DEFAULT_ICE_SERVERS;
        return {
          iceServers,
          iceTransportPolicy: data.relayOnly ? "relay" : "all",
        };
      }
    } catch {
      // Fall back to public STUN.
    }
    return { iceServers: DEFAULT_ICE_SERVERS };
  }

  private async startPeerConnection(isOfferer: boolean): Promise<void> {
    if (this.connecting || this.pc !== null) {
      return;
    }
    this.connecting = true;
    this.errorText = null;
    this.notify();

    try {
      const stream = await this.ensureLocalMic();
      const rtcConfig = await this.fetchIceConfig();

      // Re-verify still opted in after async mic/ICE fetches.
      const check = this.inspectTable();
      if (
        !check.eligible ||
        check.mySeatIdx === -1 ||
        !check.voiceFlags[0] ||
        !check.voiceFlags[1]
      ) {
        this.connecting = false;
        this.notify();
        return;
      }

      const pc = new RTCPeerConnection(rtcConfig);
      this.pc = pc;
      this.pcState = pc.connectionState;
      this.pendingIce = [];

      for (const track of stream.getTracks()) {
        pc.addTrack(track, stream);
      }

      pc.onicecandidate = (ev) => {
        if (ev.candidate !== null) {
          this.session.sendVoiceSignal("ice", JSON.stringify(ev.candidate.toJSON()));
        }
      };

      pc.ontrack = (ev) => {
        const remoteStream = ev.streams[0] ?? new MediaStream([ev.track]);
        this.attachRemoteStream(remoteStream);
      };

      pc.onconnectionstatechange = () => {
        if (this.pc !== pc) {
          return;
        }
        this.pcState = pc.connectionState;
        this.onActiveChange(this.pcState === "connected");
        if (this.pcState === "failed") {
          this.errorText = "Voice connection failed (firewall/NAT).";
        }
        this.notify();
      };

      if (isOfferer) {
        const offer = await pc.createOffer();
        await pc.setLocalDescription(offer);
        if (offer.sdp !== undefined) {
          this.session.sendVoiceSignal("offer", offer.sdp);
        }
      }
    } catch {
      this.errorText = "Could not start voice connection.";
      this.teardownPeerConnection();
    } finally {
      this.connecting = false;
      this.notify();
    }
  }

  private async handleSignal(sig: VoiceSignalDto): Promise<void> {
    const { eligible, mySeatIdx, voiceFlags } = this.inspectTable();
    if (!eligible || mySeatIdx === -1 || !voiceFlags[0] || !voiceFlags[1]) {
      return;
    }

    try {
      if (sig.kind === "offer") {
        if (this.pc === null) {
          await this.startPeerConnection(false);
        }
        const pc = this.pc;
        if (pc === null) {
          return;
        }
        await pc.setRemoteDescription({ type: "offer", sdp: sig.payload });
        await this.flushPendingIce(pc);
        const answer = await pc.createAnswer();
        await pc.setLocalDescription(answer);
        if (answer.sdp !== undefined) {
          this.session.sendVoiceSignal("answer", answer.sdp);
        }
      } else if (sig.kind === "answer") {
        const pc = this.pc;
        if (pc === null || pc.signalingState !== "have-local-offer") {
          return;
        }
        await pc.setRemoteDescription({ type: "answer", sdp: sig.payload });
        await this.flushPendingIce(pc);
      } else if (sig.kind === "ice") {
        const cand = JSON.parse(sig.payload) as RTCIceCandidateInit;
        const pc = this.pc;
        if (pc === null || pc.remoteDescription === null) {
          this.pendingIce.push(cand);
        } else {
          await pc.addIceCandidate(cand);
        }
      }
    } catch {
      // Ignore stale or out-of-order signaling frames cleanly.
    }
  }

  private async flushPendingIce(pc: RTCPeerConnection): Promise<void> {
    const queued = this.pendingIce.splice(0, this.pendingIce.length);
    for (const cand of queued) {
      try {
        await pc.addIceCandidate(cand);
      } catch {
        // Ignore stale candidate.
      }
    }
  }

  private attachRemoteStream(stream: MediaStream): void {
    if (this.remoteAudio === null) {
      const audio = document.createElement("audio");
      audio.autoplay = true;
      audio.setAttribute("playsinline", "");
      audio.muted = this.masterMuted;
      audio.volume = this.masterVolume;
      this.remoteAudio = audio;
    }
    this.remoteAudio.srcObject = stream;
    void this.remoteAudio.play().catch(() => {});

    const ctx = this.ensureAudioCtx();
    if (ctx !== null) {
      if (ctx.state === "suspended") {
        void ctx.resume().catch(() => {});
      }
      try {
        const src = ctx.createMediaStreamSource(stream);
        const analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        src.connect(analyser);
        this.remoteAnalyser = analyser;
        this.startMeterLoop();
      } catch {
        // Metering is purely visual; ignore if AudioContext cannot bind stream.
      }
    }
  }

  private attachLocalMeter(stream: MediaStream): void {
    const ctx = this.ensureAudioCtx();
    if (ctx === null) {
      return;
    }
    try {
      const src = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 256;
      src.connect(analyser);
      this.localAnalyser = analyser;
      this.startMeterLoop();
    } catch {
      // Ignore metering failure.
    }
  }

  private ensureAudioCtx(): AudioContext | null {
    if (this.audioCtx !== null) {
      return this.audioCtx;
    }
    const Ctor = window.AudioContext;
    if (typeof Ctor !== "function") {
      return null;
    }
    try {
      this.audioCtx = new Ctor();
      return this.audioCtx;
    } catch {
      return null;
    }
  }

  private startMeterLoop(): void {
    if (this.meterTimer !== null) {
      return;
    }
    const buf = new Uint8Array(128);
    const readRms = (analyser: AnalyserNode | null): number => {
      if (analyser === null) {
        return 0;
      }
      analyser.getByteTimeDomainData(buf);
      let sum = 0;
      for (const sample of buf) {
        const norm = (sample - 128) / 128;
        sum += norm * norm;
      }
      return Math.sqrt(sum / buf.length);
    };

    this.meterTimer = window.setInterval(() => {
      const nextLocal = readRms(this.localAnalyser) > 0.035;
      const nextRemote = readRms(this.remoteAnalyser) > 0.035;
      if (nextLocal !== this.localSpeaking || nextRemote !== this.remoteSpeaking) {
        this.localSpeaking = nextLocal;
        this.remoteSpeaking = nextRemote;
        this.notify();
      }
    }, 120);
  }

  private teardownPeerConnection(): void {
    if (this.pc !== null) {
      this.pc.onicecandidate = null;
      this.pc.ontrack = null;
      this.pc.onconnectionstatechange = null;
      this.pc.close();
      this.pc = null;
    }
    this.pcState = "new";
    this.pendingIce = [];
    this.remoteAnalyser = null;
    this.remoteSpeaking = false;
    if (this.remoteAudio !== null) {
      this.remoteAudio.pause();
      this.remoteAudio.srcObject = null;
      this.remoteAudio = null;
    }
    this.onActiveChange(false);
  }

  private teardownAll(): void {
    this.teardownPeerConnection();
    if (this.localStream !== null) {
      for (const track of this.localStream.getTracks()) {
        track.stop();
      }
      this.localStream = null;
    }
    this.localAnalyser = null;
    this.localSpeaking = false;
    this.micMuted = false;
    if (this.meterTimer !== null) {
      window.clearInterval(this.meterTimer);
      this.meterTimer = null;
    }
    if (this.audioCtx !== null) {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
  }

  private notify(): void {
    for (const fn of this.listeners) {
      fn();
    }
  }
}

function formatMicError(err: unknown): string {
  const name = err instanceof Error ? err.name : "";
  if (name === "NotAllowedError" || name === "PermissionDeniedError") {
    return "Mic blocked (NotAllowedError) — check browser/OS mic permissions & close floating screen overlays.";
  }
  if (name === "NotFoundError" || name === "DevicesNotFoundError") {
    return "No microphone found on this device (NotFoundError).";
  }
  if (name === "NotReadableError" || name === "TrackStartError") {
    return "Microphone is busy in another app (NotReadableError).";
  }
  if (name === "SecurityError") {
    return "Microphone requires HTTPS in a full browser (not an in-app browser).";
  }
  return name !== ""
    ? `Microphone unavailable (${name}).`
    : "Microphone access denied or unavailable.";
}
