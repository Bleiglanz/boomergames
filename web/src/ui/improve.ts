/**
 * Dedicated `/improve` public feedback, bug report & ideas chat with Claude participation.
 *
 * - Persisted permanently in PostgreSQL (`improve_messages` table) with UTC timestamps.
 * - Zero cookies: optionally reuses `boomer_session_token_v1` in `localStorage` via Bearer auth
 *   and stores optional guest display name in `localStorage`.
 * - Renders chat messages with safe KaTeX support (`appendChatTextWithKatex`).
 */

import { getStrings, type Lang } from "../i18n/strings.js";
import { appendChatTextWithKatex } from "./chat_math.js";

interface ImproveMessageDto {
  readonly id: number;
  readonly authorName: string;
  readonly isAi: boolean;
  readonly message: string;
  readonly createdAt: string;
}

interface ImproveListResponse {
  readonly aiAvailable: boolean;
  readonly messages: readonly ImproveMessageDto[];
}

interface ImprovePostResponse {
  readonly message: ImproveMessageDto;
  readonly aiPending: boolean;
}

const SESSION_TOKEN_KEY = "boomer_session_token_v1";
const IMPROVE_NAME_KEY = "boomer_improve_name_v1";
const POLL_INTERVAL_MS = 6_000;

function readStorage(key: string): string | null {
  try {
    const val = window.localStorage.getItem(key);
    return val !== null && val.trim() !== "" ? val.trim() : null;
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    if (value.trim() === "") {
      window.localStorage.removeItem(key);
    } else {
      window.localStorage.setItem(key, value.trim());
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

function formatTimestamp(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) {
    return iso;
  }
  return d.toLocaleString(undefined, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function mountImprovePage(
  root: HTMLElement,
  initialLang: Lang,
  onLangChange: (lang: Lang) => void,
): void {
  let lang: Lang = initialLang;
  let aiAvailable = false;
  let messages: readonly ImproveMessageDto[] = [];
  let loading = true;
  let sending = false;
  let aiThinking = false;
  let offlineHost = false;
  let errorText: string | null = null;
  let lastRenderKey = "";
  let guestName = readStorage(IMPROVE_NAME_KEY) ?? "";
  let draftMessage = "";
  const sessionToken = readStorage(SESSION_TOKEN_KEY);

  const timers: number[] = [];
  const scheduleOnce = (fn: () => void, ms: number): void => {
    const id = window.setTimeout(fn, ms);
    timers.push(id);
  };

  let logEl: HTMLElement | null = null;
  let thinkingEl: HTMLElement | null = null;
  let errEl: HTMLElement | null = null;
  let aiBadgeEl: HTMLElement | null = null;
  let sendBtnEl: HTMLButtonElement | null = null;
  let msgInputEl: HTMLTextAreaElement | null = null;

  const syncDynamic = (forceScroll = false): void => {
    const s = getStrings(lang);

    if (aiBadgeEl !== null) {
      aiBadgeEl.textContent = aiAvailable ? s.improveClaudeActive : s.improveClaudeOffline;
      aiBadgeEl.className = aiAvailable ? "notice-banner" : "status-box";
    }

    if (errEl !== null) {
      if (errorText !== null) {
        errEl.textContent = errorText;
        errEl.style.display = "";
      } else {
        errEl.textContent = "";
        errEl.style.display = "none";
      }
    }

    if (thinkingEl !== null) {
      thinkingEl.textContent = s.improveClaudeThinking;
      thinkingEl.style.display = aiThinking ? "" : "none";
    }

    if (sendBtnEl !== null) {
      sendBtnEl.disabled = sending || offlineHost;
    }
    if (msgInputEl !== null) {
      msgInputEl.disabled = offlineHost;
    }

    if (logEl === null) {
      return;
    }

    const last = messages[messages.length - 1];
    const key = `${lang}:${loading ? 1 : 0}:${messages.length}:${last?.id ?? 0}`;
    if (key === lastRenderKey) {
      return;
    }
    const wasNearBottom =
      forceScroll ||
      lastRenderKey === "" ||
      logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 64;
    lastRenderKey = key;

    logEl.innerHTML = "";
    if (loading && messages.length === 0) {
      const p = document.createElement("div");
      p.className = "chat-sys-line";
      p.textContent = "…";
      logEl.append(p);
      return;
    }

    if (messages.length === 0) {
      const empty = document.createElement("div");
      empty.className = "chat-sys-line";
      empty.textContent = s.improveEmpty;
      logEl.append(empty);
      return;
    }

    for (const msg of messages) {
      const item = document.createElement("article");
      item.className = msg.isAi ? "improve-msg chat-ai-line" : "improve-msg";

      const head = document.createElement("div");
      head.className = "improve-msg-head";
      const author = document.createElement("strong");
      author.textContent = msg.isAi ? `🤖 ${msg.authorName}` : msg.authorName;
      const ts = document.createElement("span");
      ts.className = "chat-ts";
      ts.textContent = formatTimestamp(msg.createdAt);
      head.append(author, ts);

      const body = document.createElement("div");
      body.className = "improve-msg-body";
      const lines = msg.message.split("\n");
      lines.forEach((line, idx) => {
        if (idx > 0) {
          body.append(document.createElement("br"));
        }
        appendChatTextWithKatex(body, line);
      });

      item.append(head, body);
      logEl.append(item);
    }

    if (wasNearBottom) {
      logEl.scrollTop = logEl.scrollHeight;
    }
  };

  const fetchMessages = async (forceScroll = false): Promise<void> => {
    try {
      const resp = await fetch("/api/improve/messages", {
        headers: { Accept: "application/json" },
        cache: "no-store",
      });
      if (!resp.ok) {
        loading = false;
        if (resp.status === 404 || resp.status === 405) {
          offlineHost = true;
          errorText = getStrings(lang).improveOfflineHost;
        }
        syncDynamic(false);
        return;
      }
      const data = (await resp.json()) as ImproveListResponse;
      if (!Array.isArray(data.messages)) {
        loading = false;
        offlineHost = true;
        errorText = getStrings(lang).improveOfflineHost;
        syncDynamic(false);
        return;
      }
      offlineHost = false;
      const prevCount = messages.length;
      aiAvailable = Boolean(data.aiAvailable);
      messages = data.messages;
      loading = false;
      if (aiThinking && messages.length > prevCount && messages[messages.length - 1]?.isAi) {
        aiThinking = false;
      }
      syncDynamic(forceScroll);
    } catch {
      loading = false;
      syncDynamic(false);
    }
  };

  const submitMessage = async (): Promise<void> => {
    if (sending) {
      return;
    }
    const s = getStrings(lang);
    const trimmed = draftMessage.trim();
    if (trimmed === "") {
      return;
    }
    sending = true;
    errorText = null;
    syncDynamic(false);

    try {
      const headers: Record<string, string> = {
        "Content-Type": "application/json",
        Accept: "application/json",
      };
      if (sessionToken !== null) {
        headers.Authorization = `Bearer ${sessionToken}`;
      }
      const payload: Record<string, string> = { message: trimmed };
      if (sessionToken === null && guestName.trim() !== "") {
        payload.name = guestName.trim();
        writeStorage(IMPROVE_NAME_KEY, guestName.trim());
      }
      const resp = await fetch("/api/improve/messages", {
        method: "POST",
        headers,
        body: JSON.stringify(payload),
        cache: "no-store",
      });
      if (resp.status === 429) {
        errorText = s.improveRateLimitErr;
      } else if (!resp.ok) {
        const body = (await resp.json().catch(() => ({}))) as { error?: string };
        errorText = body.error !== undefined ? `${s.improveGenericErr} (${body.error})` : s.improveGenericErr;
      } else {
        const data = (await resp.json()) as ImprovePostResponse;
        draftMessage = "";
        if (msgInputEl !== null) {
          msgInputEl.value = "";
        }
        if (!messages.some((m) => m.id === data.message.id)) {
          messages = [...messages, data.message];
        }
        if (data.aiPending) {
          aiThinking = true;
          scheduleOnce(() => void fetchMessages(true), 1_600);
          scheduleOnce(() => void fetchMessages(true), 3_500);
          scheduleOnce(() => {
            void fetchMessages(true).finally(() => {
              aiThinking = false;
              syncDynamic(false);
            });
          }, 7_000);
        }
      }
    } catch {
      errorText = s.improveGenericErr;
    } finally {
      sending = false;
      syncDynamic(true);
    }
  };

  const renderShell = (): void => {
    const s = getStrings(lang);
    document.documentElement.lang = lang;
    document.title = `Boomergames — ${s.improvePageTitle}`;
    root.innerHTML = "";
    lastRenderKey = "";

    const header = document.createElement("header");
    header.className = "top-bar";

    const brand = document.createElement("div");
    brand.className = "brand";
    const h1 = document.createElement("h1");
    h1.className = "brand-title";
    h1.textContent = `Boomergames — ${s.improvePageTitle}`;
    const badge = document.createElement("span");
    badge.className = "brand-badge";
    badge.textContent = s.improvePageBadge;
    brand.append(h1, badge);

    const controls = document.createElement("div");
    controls.className = "top-controls";

    const backLink = document.createElement("a");
    backLink.href = "/";
    backLink.className = "classic-btn primary";
    backLink.style.textDecoration = "none";
    backLink.style.display = "inline-flex";
    backLink.style.alignItems = "center";
    backLink.textContent = s.improveBackHome;

    const refreshBtn = document.createElement("button");
    refreshBtn.type = "button";
    refreshBtn.className = "classic-btn";
    refreshBtn.textContent = s.improveRefreshBtn;
    refreshBtn.addEventListener("click", () => {
      void fetchMessages(true);
    });

    const langBtn = document.createElement("button");
    langBtn.type = "button";
    langBtn.className = "classic-btn";
    langBtn.textContent = lang === "en" ? "DE" : "EN";
    langBtn.addEventListener("click", () => {
      lang = lang === "en" ? "de" : "en";
      onLangChange(lang);
      renderShell();
    });

    controls.append(backLink, refreshBtn, langBtn);
    header.append(brand, controls);
    root.append(header);

    const main = document.createElement("main");
    main.id = "main-content";
    main.className = "main-area improve-page";

    const introPanel = document.createElement("section");
    introPanel.className = "lounge-panel";
    const introHeading = document.createElement("h2");
    introHeading.textContent = s.improveCalloutTitle;
    const introP = document.createElement("p");
    introP.className = "improve-intro-text";
    introP.textContent = s.improvePageIntro;
    aiBadgeEl = document.createElement("div");
    introPanel.append(introHeading, introP, aiBadgeEl);

    const chatPanel = document.createElement("section");
    chatPanel.className = "lounge-panel improve-chat-panel";

    errEl = document.createElement("div");
    errEl.className = "error-banner";
    errEl.setAttribute("role", "alert");
    errEl.style.display = "none";

    logEl = document.createElement("div");
    logEl.className = "chat-log improve-chat-log";
    logEl.setAttribute("role", "log");
    logEl.setAttribute("aria-live", "polite");

    thinkingEl = document.createElement("div");
    thinkingEl.className = "notice-banner";
    thinkingEl.style.display = "none";

    const form = document.createElement("form");
    form.className = "improve-form";

    const metaRow = document.createElement("div");
    metaRow.className = "improve-meta-row";
    if (sessionToken !== null) {
      const signedNote = document.createElement("span");
      signedNote.className = "roster-sub";
      signedNote.textContent = `✓ ${s.improveSignedInHint}`;
      metaRow.append(signedNote);
    } else {
      const nameLabel = document.createElement("label");
      nameLabel.htmlFor = "improve-name-input";
      nameLabel.className = "roster-sub";
      nameLabel.textContent = s.improveNameLabel;

      const nameInput = document.createElement("input");
      nameInput.id = "improve-name-input";
      nameInput.type = "text";
      nameInput.className = "classic-input improve-name-input";
      nameInput.maxLength = 24;
      nameInput.placeholder = s.improveNamePlaceholder;
      nameInput.value = guestName;
      nameInput.addEventListener("input", () => {
        guestName = nameInput.value;
      });
      metaRow.append(nameLabel, nameInput);
    }

    const inputRow = document.createElement("div");
    inputRow.className = "improve-input-row";

    const textarea = document.createElement("textarea");
    textarea.className = "classic-input improve-textarea";
    textarea.rows = 2;
    textarea.maxLength = 800;
    textarea.placeholder = s.improveMsgPlaceholder;
    textarea.value = draftMessage;
    textarea.addEventListener("input", () => {
      draftMessage = textarea.value;
    });
    textarea.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.shiftKey) {
        ev.preventDefault();
        void submitMessage();
      }
    });
    msgInputEl = textarea;

    const submitBtn = document.createElement("button");
    submitBtn.type = "submit";
    submitBtn.className = "classic-btn primary";
    submitBtn.textContent = s.improveSendBtn;
    sendBtnEl = submitBtn;

    form.addEventListener("submit", (ev) => {
      ev.preventDefault();
      void submitMessage();
    });

    inputRow.append(textarea, submitBtn);
    form.append(metaRow, inputRow);
    chatPanel.append(errEl, logEl, thinkingEl, form);

    main.append(introPanel, chatPanel);
    root.append(main);

    const footer = document.createElement("footer");
    footer.className = "footer-bar";
    const row = document.createElement("div");
    row.className = "footer-row";
    const note = document.createElement("span");
    note.textContent = s.footerNote;
    const links = document.createElement("span");
    links.className = "footer-links";
    const aboutA = document.createElement("a");
    aboutA.href = "/impressum";
    aboutA.target = "_blank";
    aboutA.rel = "noopener";
    aboutA.textContent = s.aboutLink;
    const privacyA = document.createElement("a");
    privacyA.href = "/privacy";
    privacyA.target = "_blank";
    privacyA.rel = "noopener";
    privacyA.textContent = s.privacyLink;
    links.append(aboutA, document.createTextNode("·"), privacyA);
    row.append(note, links);
    footer.append(row);
    root.append(footer);

    syncDynamic(false);
  };

  renderShell();
  void fetchMessages(true);

  const pollId = window.setInterval(() => {
    if (!document.hidden) {
      void fetchMessages(false);
    }
  }, POLL_INTERVAL_MS);

  window.addEventListener(
    "beforeunload",
    () => {
      window.clearInterval(pollId);
      for (const id of timers) {
        window.clearTimeout(id);
      }
    },
    { once: true },
  );
}
