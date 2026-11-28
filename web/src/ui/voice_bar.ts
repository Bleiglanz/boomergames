import type { VoiceManager } from "../audio/voice.js";
import type { Strings } from "../i18n/strings.js";

export interface VoiceBarWidget {
  readonly root: HTMLElement;
  sync(s: Strings): void;
}

/**
 * Reusable 1-on-1 Table Voice Chat bar used in both the Table Room and Active Online Match HUD.
 * Automatically hides itself for spectators and House Bot tables.
 */
export function buildVoiceBar(voice: VoiceManager, initialStrings: Strings): VoiceBarWidget {
  let strings = initialStrings;

  const root = document.createElement("div");
  root.className = "voice-bar";

  const toggleBtn = document.createElement("button");
  toggleBtn.type = "button";
  toggleBtn.className = "classic-btn btn-sm";
  toggleBtn.addEventListener("click", () => {
    void voice.toggleVoice();
  });

  const muteBtn = document.createElement("button");
  muteBtn.type = "button";
  muteBtn.className = "classic-btn btn-sm";
  muteBtn.addEventListener("click", () => {
    voice.toggleMicMute();
  });

  const statusSpan = document.createElement("span");
  statusSpan.className = "voice-status-text";

  const speakingBadge = document.createElement("span");
  speakingBadge.className = "voice-speaking-badge";

  root.append(toggleBtn, muteBtn, statusSpan, speakingBadge);

  const sync = (nextStrings: Strings): void => {
    strings = nextStrings;
    const st = voice.getState();
    if (!st.eligible) {
      root.style.display = "none";
      return;
    }
    root.style.display = "flex";
    root.className = st.phase === "connected" ? "voice-bar voice-live" : "voice-bar";

    let toggleLabel = strings.voiceOff;
    if (st.phase === "connected") {
      toggleLabel = strings.voiceConnected;
    } else if (st.phase === "connecting") {
      toggleLabel = strings.voiceConnecting;
    } else if (st.phase === "waiting_peer") {
      toggleLabel = strings.voiceWaiting;
    }
    toggleBtn.textContent = toggleLabel;
    toggleBtn.title = strings.voiceTooltip;
    toggleBtn.className = st.myOptIn
      ? "classic-btn btn-sm active-toggle"
      : st.peerOptIn
        ? "classic-btn btn-sm primary"
        : "classic-btn btn-sm";
    toggleBtn.setAttribute("aria-pressed", String(st.myOptIn));

    if (st.myOptIn) {
      muteBtn.style.display = "";
      muteBtn.textContent = st.micMuted ? strings.voiceUnmuteMic : strings.voiceMuteMic;
      muteBtn.className = st.micMuted ? "classic-btn btn-sm active-toggle" : "classic-btn btn-sm";
      muteBtn.setAttribute("aria-pressed", String(st.micMuted));
    } else {
      muteBtn.style.display = "none";
    }

    if (st.errorText !== null) {
      statusSpan.className = "voice-error-text";
      statusSpan.textContent = st.errorText;
      statusSpan.style.display = "";
    } else if (!st.myOptIn && st.peerOptIn) {
      statusSpan.className = "voice-status-text";
      statusSpan.textContent = strings.voicePeerReadyHint;
      statusSpan.style.display = "";
    } else {
      statusSpan.textContent = "";
      statusSpan.style.display = "none";
    }

    if (st.phase === "connected" && (st.localSpeaking || st.remoteSpeaking)) {
      speakingBadge.textContent = `🗣️ ${strings.voiceSpeaking}`;
      speakingBadge.style.display = "inline-flex";
    } else {
      speakingBadge.style.display = "none";
    }
  };

  sync(strings);
  return { root, sync };
}
