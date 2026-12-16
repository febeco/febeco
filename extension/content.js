(() => {
  if (window.top !== window.self) return;
  if (document.getElementById("febeco-brand-badge-host")) return;

  const STORAGE_KEY = "febeco_badge_compact_v1";
  const host = document.createElement("div");
  host.id = "febeco-brand-badge-host";
  host.style.cssText =
    "position:fixed;inset:0;z-index:2147483647;pointer-events:none;margin:0;padding:0;line-height:0;";

  const shadow = host.attachShadow({ mode: "closed" });

  const style = document.createElement("style");
  style.textContent = `
    .glow-frame {
      position: fixed;
      inset: 0;
      pointer-events: none;
      box-sizing: border-box;
      opacity: 0;
      transition: opacity 0.25s ease, box-shadow 0.25s ease;
    }
    .glow-frame.working {
      opacity: 1;
      box-shadow:
        inset 0 0 0 5px rgba(56, 189, 248, 0.96),
        inset 0 0 22px rgba(59, 130, 246, 0.62),
        inset 0 0 48px rgba(37, 99, 235, 0.34);
      animation: febeco-cobalt-breathe 2.0s ease-in-out infinite;
    }
    .glow-frame.needs-human {
      opacity: 1;
      box-shadow:
        inset 0 0 0 5px rgba(251, 146, 60, 0.96),
        inset 0 0 24px rgba(249, 115, 22, 0.62),
        inset 0 0 48px rgba(234, 88, 12, 0.34);
      animation: febeco-amber-breathe 1.5s ease-in-out infinite;
    }
    @keyframes febeco-cobalt-breathe {
      50% {
        box-shadow:
          inset 0 0 0 5px rgba(59, 130, 246, 0.78),
          inset 0 0 14px rgba(56, 189, 248, 0.35),
          inset 0 0 32px rgba(59, 130, 246, 0.18);
      }
    }
    @keyframes febeco-amber-breathe {
      50% {
        box-shadow:
          inset 0 0 0 5px rgba(249, 115, 22, 0.72),
          inset 0 0 14px rgba(251, 146, 60, 0.32),
          inset 0 0 32px rgba(249, 115, 22, 0.16);
      }
    }
    .bar {
      position: fixed;
      top: 10px;
      left: 10px;
      display: inline-flex;
      align-items: center;
      gap: 6px;
      pointer-events: auto;
    }
    .badge {
      display: inline-flex;
      align-items: center;
      gap: 7px;
      height: 28px;
      padding: 0 11px 0 6px;
      border-radius: 999px;
      background: rgba(11, 14, 24, 0.82);
      backdrop-filter: blur(12px);
      -webkit-backdrop-filter: blur(12px);
      border: 1px solid rgba(99, 179, 255, 0.28);
      box-shadow: 0 4px 16px rgba(0, 0, 0, 0.35), inset 0 1px 0 rgba(255, 255, 255, 0.08);
      color: #f0f6ff;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Malgun Gothic", sans-serif;
      font-size: 12.5px;
      font-weight: 600;
      letter-spacing: 0.03em;
      cursor: pointer;
      user-select: none;
      opacity: 0.76;
      transition: opacity 0.18s ease, transform 0.18s ease, padding 0.18s ease, border-color 0.18s ease;
    }
    .badge:hover {
      opacity: 1;
      border-color: rgba(115, 210, 255, 0.65);
      transform: translateY(-1px);
    }
    .badge.compact {
      padding: 0 5px;
      gap: 0;
      opacity: 0.52;
    }
    .badge.compact:hover { opacity: 0.96; }
    .badge.compact .label,
    .badge.compact .caret { display: none; }
    .caret {
      font-size: 9px;
      color: rgba(186, 224, 255, 0.78);
      line-height: 1;
      margin-left: -2px;
      transition: transform 0.16s ease;
    }
    .badge[aria-expanded="true"] .caret {
      transform: rotate(180deg);
    }
    .mode-menu {
      position: fixed;
      top: 44px;
      left: 10px;
      min-width: 232px;
      padding: 6px;
      border-radius: 14px;
      background: rgba(11, 15, 28, 0.94);
      backdrop-filter: blur(18px);
      -webkit-backdrop-filter: blur(18px);
      border: 1px solid rgba(99, 179, 255, 0.34);
      box-shadow: 0 14px 36px rgba(0, 0, 0, 0.55), inset 0 1px 0 rgba(255, 255, 255, 0.08);
      display: none;
      flex-direction: column;
      gap: 3px;
      pointer-events: auto;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Malgun Gothic", sans-serif;
    }
    .mode-menu.open { display: flex; }
    .mode-header {
      padding: 4px 8px 6px;
      font-size: 11px;
      font-weight: 700;
      letter-spacing: 0.04em;
      color: rgba(148, 197, 255, 0.85);
      border-bottom: 1px solid rgba(148, 163, 184, 0.16);
      margin-bottom: 2px;
    }
    .mode-item {
      display: flex;
      align-items: center;
      gap: 9px;
      width: 100%;
      padding: 7px 9px;
      border-radius: 9px;
      border: 1px solid transparent;
      background: transparent;
      color: #e6f0ff;
      text-align: left;
      cursor: pointer;
      transition: background 0.14s ease, border-color 0.14s ease;
    }
    .mode-item:hover {
      background: rgba(56, 189, 248, 0.14);
      border-color: rgba(56, 189, 248, 0.3);
    }
    .mode-item.active {
      background: rgba(59, 130, 246, 0.22);
      border-color: rgba(96, 165, 250, 0.65);
    }
    .mode-dot {
      width: 8px;
      height: 8px;
      border-radius: 50%;
      flex-shrink: 0;
    }
    .mode-meta {
      display: flex;
      flex-direction: column;
      gap: 2px;
      flex: 1;
      min-width: 0;
    }
    .mode-name {
      font-size: 12.5px;
      font-weight: 700;
      color: #f8fbff;
      line-height: 1.15;
    }
    .mode-desc {
      font-size: 10.5px;
      color: rgba(191, 219, 254, 0.72);
      line-height: 1.2;
    }
    .mode-check {
      font-size: 12px;
      font-weight: 700;
      color: #38bdf8;
      opacity: 0;
      width: 14px;
      text-align: right;
    }
    .mode-item.active .mode-check { opacity: 1; }
    .mode-sep {
      height: 1px;
      background: rgba(148, 163, 184, 0.16);
      margin: 3px 4px;
    }
    .mode-util {
      display: flex;
      align-items: center;
      justify-content: space-between;
      width: 100%;
      padding: 6px 9px;
      border-radius: 8px;
      border: none;
      background: transparent;
      color: rgba(203, 213, 225, 0.84);
      font-size: 11.5px;
      font-weight: 600;
      cursor: pointer;
    }
    .mode-util:hover {
      background: rgba(148, 163, 184, 0.14);
      color: #ffffff;
    }
    .upd-toast {
      position: fixed;
      top: 10px;
      right: 14px;
      display: none;
      align-items: center;
      gap: 4px;
      pointer-events: auto;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Malgun Gothic", sans-serif;
    }
    .upd-toast.show { display: inline-flex; }
    .upd-restart {
      display: inline-flex;
      align-items: center;
      gap: 6px;
      height: 30px;
      padding: 0 13px;
      border-radius: 999px;
      border: 1px solid rgba(110, 231, 183, 0.65);
      background: linear-gradient(135deg, #10b981 0%, #059669 100%);
      color: #ffffff;
      font-size: 12.5px;
      font-weight: 700;
      cursor: pointer;
      user-select: none;
      box-shadow: 0 0 18px rgba(16, 185, 129, 0.52), 0 4px 14px rgba(0, 0, 0, 0.35);
      transition: transform 0.15s ease, filter 0.15s ease;
    }
    .upd-restart:hover:not(:disabled) { filter: brightness(1.08); transform: translateY(-1px); }
    .upd-restart:disabled { opacity: 0.78; cursor: wait; }
    .upd-dismiss {
      width: 24px;
      height: 24px;
      border-radius: 50%;
      border: 1px solid rgba(148, 163, 184, 0.35);
      background: rgba(11, 15, 28, 0.82);
      color: rgba(226, 232, 240, 0.85);
      font-size: 13px;
      line-height: 1;
      cursor: pointer;
      display: inline-flex;
      align-items: center;
      justify-content: center;
    }
    .upd-dismiss:hover { background: rgba(30, 41, 59, 0.96); color: #ffffff; }
    .badge.working {
      opacity: 0.98;
      border-color: rgba(59, 130, 246, 0.95);
      box-shadow: 0 0 16px rgba(59, 130, 246, 0.65);
    }
    .badge.compact.working,
    .badge.compact.needs-human {
      padding: 0 11px 0 6px;
      gap: 7px;
    }
    .badge.compact.working .label,
    .badge.compact.needs-human .label {
      display: inline;
    }
    .badge.needs-human {
      opacity: 1;
      border-color: #f97316;
      box-shadow: 0 0 16px rgba(249, 115, 22, 0.85);
    }
    .badge.needs-human .label {
      background: none;
      color: #fed7aa;
    }
    .ctrl-btn {
      display: none;
      align-items: center;
      height: 28px;
      padding: 0 11px;
      border-radius: 999px;
      border: 1px solid transparent;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Malgun Gothic", sans-serif;
      font-size: 12px;
      font-weight: 700;
      cursor: pointer;
      user-select: none;
      box-shadow: 0 4px 14px rgba(0, 0, 0, 0.38);
      transition: transform 0.15s ease, filter 0.15s ease;
    }
    .ctrl-btn:hover { filter: brightness(1.1); transform: translateY(-1px); }
    .ctrl-btn.take {
      display: inline-flex;
      background: linear-gradient(135deg, #f97316 0%, #ea580c 100%);
      color: #ffffff;
      border-color: rgba(255, 237, 213, 0.35);
    }
    .ctrl-btn.give {
      display: inline-flex;
      background: linear-gradient(135deg, #3b82f6 0%, #2563eb 100%);
      color: #ffffff;
      border-color: rgba(219, 234, 254, 0.35);
    }
    .fw-badge {
      display: none;
      align-items: center;
      gap: 5px;
      height: 28px;
      padding: 0 11px;
      border-radius: 999px;
      border: 1px solid transparent;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Malgun Gothic", sans-serif;
      font-size: 12px;
      font-weight: 700;
      line-height: 1;
      user-select: none;
      box-shadow: 0 4px 14px rgba(0, 0, 0, 0.38);
    }
    .fw-badge.require-approval {
      display: inline-flex;
      background: rgba(120, 53, 15, 0.92);
      color: #fde68a;
      border-color: rgba(251, 191, 36, 0.85);
    }
    .fw-badge.blocked {
      display: inline-flex;
      background: rgba(127, 29, 29, 0.94);
      color: #fecaca;
      border-color: rgba(248, 113, 113, 0.9);
    }
    @media (prefers-reduced-motion: reduce) {
      .glow-frame.working, .glow-frame.needs-human { animation: none; }
    }
    .orb {
      width: 18px;
      height: 18px;
      border-radius: 50%;
      object-fit: cover;
      display: block;
      box-shadow: 0 0 8px rgba(72, 198, 255, 0.55);
    }
    .label {
      background: linear-gradient(90deg, #e8f5ff 0%, #7ad7ff 60%, #a58bff 100%);
      -webkit-background-clip: text;
      background-clip: text;
      color: transparent;
      line-height: 1;
    }
  `;

  const glowFrame = document.createElement("div");
  glowFrame.className = "glow-frame";

  const bar = document.createElement("div");
  bar.className = "bar";

  const badge = document.createElement("button");
  badge.type = "button";
  badge.className = "badge";
  badge.setAttribute("aria-haspopup", "menu");
  badge.setAttribute("aria-expanded", "false");
  const TITLE = "Febeco Browser — 클릭하여 모드 선택 (Auto MoE / Pure / Media / Social / Turbo)";
  badge.title = TITLE;

  try {
    if (window.localStorage.getItem(STORAGE_KEY) === "1") {
      badge.classList.add("compact");
    }
  } catch (_) {}

  const img = document.createElement("img");
  img.className = "orb";
  img.src = chrome.runtime.getURL("assets/orb_48.png");
  img.alt = "Febeco";

  const label = document.createElement("span");
  label.className = "label";
  label.textContent = "febeco";

  const caret = document.createElement("span");
  caret.className = "caret";
  caret.textContent = "▾";

  badge.appendChild(img);
  badge.appendChild(label);
  badge.appendChild(caret);

  const MODE_ITEMS = [
    { id: "auto", name: "Auto MoE", desc: "사이트별 자동 최적화 (기본)", color: "#38bdf8" },
    { id: "pure", name: "Pure", desc: "순정 크롬 100% 호환", color: "#94a3b8" },
    { id: "media", name: "Media", desc: "4K·유튜브 프레임/버퍼 최적화", color: "#f43f5e" },
    { id: "social", name: "Social", desc: "인스타·SNS 메모리 절감", color: "#a855f7" },
    { id: "turbo", name: "Turbo", desc: "초고속 경량 로딩 (AI/텍스트)", color: "#22c55e" },
  ];

  const modeMenu = document.createElement("div");
  modeMenu.className = "mode-menu";
  modeMenu.setAttribute("role", "menu");

  const modeHeader = document.createElement("div");
  modeHeader.className = "mode-header";
  modeHeader.textContent = "FEBECO 모드 선택";
  modeMenu.appendChild(modeHeader);

  const modeButtons = new Map();
  let selectedMode = "auto";

  const closeMenu = () => {
    modeMenu.classList.remove("open");
    badge.setAttribute("aria-expanded", "false");
  };

  const applyModeSelection = (modeId) => {
    selectedMode = modeId;
    const root = document.documentElement;
    if (root) {
      root.setAttribute("data-febeco-mode-req", JSON.stringify({ mode: modeId, ts: Date.now() }));
      root.setAttribute("data-febeco-mode-sel", modeId);
      if (modeId !== "auto" && Object.hasOwn(EXPERTS, modeId)) {
        root.setAttribute("data-febeco-expert", EXPERTS[modeId]);
      }
    }
    try {
      window.__FEBECO_MODE_REQ__ = modeId;
      window.__FEBECO_MODE_SEL__ = modeId;
      if (modeId !== "auto" && Object.hasOwn(EXPERTS, modeId)) {
        window.__FEBECO_EXPERT__ = EXPERTS[modeId];
      }
    } catch (_) {}
    closeMenu();
    render();
  };

  for (const item of MODE_ITEMS) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "mode-item";
    btn.setAttribute("role", "menuitemradio");
    btn.dataset.mode = item.id;

    const dot = document.createElement("span");
    dot.className = "mode-dot";
    dot.style.background = item.color;
    dot.style.boxShadow = `0 0 8px ${item.color}`;

    const meta = document.createElement("span");
    meta.className = "mode-meta";
    const nameEl = document.createElement("span");
    nameEl.className = "mode-name";
    nameEl.textContent = item.name;
    const descEl = document.createElement("span");
    descEl.className = "mode-desc";
    descEl.textContent = item.desc;
    meta.appendChild(nameEl);
    meta.appendChild(descEl);

    const chk = document.createElement("span");
    chk.className = "mode-check";
    chk.textContent = "✓";

    btn.appendChild(dot);
    btn.appendChild(meta);
    btn.appendChild(chk);
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      applyModeSelection(item.id);
    });
    modeMenu.appendChild(btn);
    modeButtons.set(item.id, btn);
  }

  const sep = document.createElement("div");
  sep.className = "mode-sep";
  modeMenu.appendChild(sep);

  const compactBtn = document.createElement("button");
  compactBtn.type = "button";
  compactBtn.className = "mode-util";
  compactBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    const compact = badge.classList.toggle("compact");
    try {
      window.localStorage.setItem(STORAGE_KEY, compact ? "1" : "0");
    } catch (_) {}
    closeMenu();
    render();
  });
  modeMenu.appendChild(compactBtn);

  const ctrlBtn = document.createElement("button");
  ctrlBtn.type = "button";
  ctrlBtn.className = "ctrl-btn";

  // Action Firewall indicator. Text is set with textContent only, never innerHTML.
  const fwBadge = document.createElement("span");
  fwBadge.className = "fw-badge";
  fwBadge.setAttribute("role", "status");
  fwBadge.setAttribute("aria-live", "polite");

  badge.addEventListener("click", (e) => {
    e.stopPropagation();
    const open = modeMenu.classList.toggle("open");
    badge.setAttribute("aria-expanded", open ? "true" : "false");
    if (open) render();
  });

  document.addEventListener("click", (e) => {
    if (!modeMenu.classList.contains("open")) return;
    if (e.composedPath && e.composedPath().includes(host)) return;
    closeMenu();
  });

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && modeMenu.classList.contains("open")) {
      closeMenu();
    }
  });

  ctrlBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    const root = document.documentElement;
    if (!root) return;
    if (ctrlBtn.classList.contains("take")) {
      root.setAttribute("data-febeco-control", "user");
      root.setAttribute(
        "data-febeco-collab",
        JSON.stringify({ mode: "needs_human", label: "내 제어 중" })
      );
      window.__FEBECO_CONTROL__ = "user";
      window.__FEBECO_COLLAB_STATUS__ = { mode: "needs_human", label: "내 제어 중" };
    } else if (ctrlBtn.classList.contains("give")) {
      root.setAttribute("data-febeco-control", "ai");
      root.setAttribute(
        "data-febeco-collab",
        JSON.stringify({ mode: "working", label: "AI 제어 중" })
      );
      window.__FEBECO_CONTROL__ = "ai";
      window.__FEBECO_COLLAB_STATUS__ = { mode: "working", label: "AI 제어 중" };
    }
    render();
  });

  bar.appendChild(badge);
  bar.appendChild(ctrlBtn);
  bar.appendChild(fwBadge);
  shadow.appendChild(style);
  shadow.appendChild(glowFrame);
  shadow.appendChild(bar);
  shadow.appendChild(modeMenu);

  // Chrome-style top-right update-ready pill: completely hidden until a verified update is ready.
  const updToast = document.createElement("div");
  updToast.className = "upd-toast";
  const updRestartBtn = document.createElement("button");
  updRestartBtn.type = "button";
  updRestartBtn.className = "upd-restart";
  updRestartBtn.title = "클릭하면 현재 열린 탭을 유지한 채 최신 버전으로 업데이트하고 재시작합니다";
  const updDismissBtn = document.createElement("button");
  updDismissBtn.type = "button";
  updDismissBtn.className = "upd-dismiss";
  updDismissBtn.textContent = "×";
  updDismissBtn.title = "나중에 업데이트";
  updToast.appendChild(updRestartBtn);
  updToast.appendChild(updDismissBtn);
  shadow.appendChild(updToast);

  let updDismissedVersion = null;
  let lastReadyVersion = "";
  updRestartBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    const root = document.documentElement;
    if (root) root.setAttribute("data-febeco-update-req", "restart");
    try { window.__FEBECO_UPDATE_REQ__ = "restart"; } catch (_) {}
    updRestartBtn.disabled = true;
    updRestartBtn.textContent = "업데이트 적용 중...";
  });
  updDismissBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    updDismissedVersion = lastReadyVersion || "1";
    updToast.classList.remove("show");
  });

  const STATES = {
    idle: { text: "febeco", className: "" },
    working: { text: "febeco · AI 제어 중", className: "working" },
    needs_human: { text: "febeco · 내 제어 중", className: "needs-human" },
  };

  const EXPERTS = {
    pure: "Pure",
    media: "Media",
    social: "Social",
    agent_turbo: "Turbo",
    turbo: "Turbo",
  };

  const readStatus = () => {
    if (window.__FEBECO_COLLAB_STATUS__) return window.__FEBECO_COLLAB_STATUS__;
    try {
      return JSON.parse(document.documentElement.getAttribute("data-febeco-collab"));
    } catch (_) {
      return null;
    }
  };

  const parseExpert = (raw) => {
    if (!raw) return null;
    let value = raw;
    if (typeof value === "string") {
      const trimmed = value.trim();
      if (trimmed.startsWith("{")) {
        try {
          value = JSON.parse(trimmed);
        } catch (_) {
          return null;
        }
      } else {
        const key = trimmed.toLowerCase();
        return Object.hasOwn(EXPERTS, key) ? EXPERTS[key] : null;
      }
    }
    if (value && typeof value === "object") {
      const candidate = value.expert || value.kind || value.badge_label || value.label;
      if (typeof candidate === "string") {
        const key = candidate.trim().toLowerCase();
        return Object.hasOwn(EXPERTS, key) ? EXPERTS[key] : null;
      }
    }
    return null;
  };

  const readExpert = () => {
    if (window.__FEBECO_EXPERT__ !== undefined && window.__FEBECO_EXPERT__ !== null) {
      return parseExpert(window.__FEBECO_EXPERT__);
    }
    return parseExpert(document.documentElement.getAttribute("data-febeco-expert"));
  };

  const FIREWALL = {
    require_approval: {
      text: "⚠ 승인 필요",
      className: "require-approval",
      hint: "Action Firewall: 사용자의 승인이 있어야 AI가 이 작업을 진행합니다",
    },
    blocked: {
      text: "⛔ 차단됨",
      className: "blocked",
      hint: "Action Firewall: 위험한 작업이라 AI가 실행할 수 없습니다",
    },
  };

  // The isolated world only sees the DOM attribute mirrored by collab-bridge.js.
  const readFirewall = () => {
    const root = document.documentElement;
    const raw = root ? root.getAttribute("data-febeco-firewall") : null;
    if (!raw || raw.length > 2048) return null;
    try {
      const value = JSON.parse(raw);
      if (!value || typeof value !== "object") return null;
      const decision = typeof value.decision === "string" ? value.decision : "";
      if (!Object.hasOwn(FIREWALL, decision)) return null;
      const summary = typeof value.summary === "string" ? value.summary.slice(0, 200) : "";
      return { decision, summary };
    } catch (_) {
      return null;
    }
  };

  const renderFirewall = () => {
    const state = readFirewall();
    if (!state) {
      if (fwBadge.className !== "fw-badge") fwBadge.className = "fw-badge";
      if (fwBadge.textContent) fwBadge.textContent = "";
      if (fwBadge.title) fwBadge.title = "";
      return;
    }
    const view = FIREWALL[state.decision];
    const className = `fw-badge ${view.className}`;
    const title = state.summary ? `${state.summary}\n${view.hint}` : view.hint;
    if (fwBadge.className !== className) fwBadge.className = className;
    if (fwBadge.textContent !== view.text) fwBadge.textContent = view.text;
    if (fwBadge.title !== title) fwBadge.title = title;
  };

  const render = () => {
    const status = readStatus();
    const control = document.documentElement
      ? document.documentElement.getAttribute("data-febeco-control")
      : null;
    let mode = status && Object.hasOwn(STATES, status.mode) ? status.mode : "idle";
    if (control === "user") mode = "needs_human";
    const { text: baseText, className } = STATES[mode];
    const expert = mode === "idle" ? readExpert() : null;
    const text = expert ? `febeco - ${expert}` : baseText;
    const detail = mode === "idle" ? "" : String((status && (status.reason || status.label)) || "").slice(0, 200);
    const title = detail ? `${detail}\n${TITLE}` : TITLE;

    if (label.textContent !== text) label.textContent = text;
    if (badge.title !== title) badge.title = title;
    badge.classList.toggle("working", className === "working");
    badge.classList.toggle("needs-human", className === "needs-human");
    glowFrame.classList.toggle("working", className === "working");
    glowFrame.classList.toggle("needs-human", className === "needs-human");

    if (mode === "working") {
      ctrlBtn.className = "ctrl-btn take";
      ctrlBtn.textContent = "권한 얻기";
      ctrlBtn.title = "클릭하면 AI 제어를 일시정지하고 내가 직접 조작합니다";
    } else if (mode === "needs_human") {
      ctrlBtn.className = "ctrl-btn give";
      ctrlBtn.textContent = "AI에 권한 주기";
      ctrlBtn.title = "클릭하면 AI가 작업을 이어서 진행합니다";
    } else {
      ctrlBtn.className = "ctrl-btn";
      ctrlBtn.textContent = "";
    }
    renderFirewall();
    let upd = null;
    try {
      const rawUpd = document.documentElement && document.documentElement.getAttribute("data-febeco-update");
      upd = rawUpd ? JSON.parse(rawUpd) : (window.__FEBECO_UPDATE__ || null);
    } catch (_) {}
    if (upd && (upd.state === "ready" || upd.state === "applying")) {
      const ver = typeof upd.latest === "string" ? upd.latest : "";
      lastReadyVersion = ver;
      if (upd.state === "applying") {
        updToast.classList.add("show");
        updRestartBtn.disabled = true;
        updRestartBtn.textContent = "업데이트 적용 중...";
        updDismissBtn.style.display = "none";
      } else if (updDismissedVersion !== (ver || "1")) {
        updToast.classList.add("show");
        updRestartBtn.disabled = false;
        const txt = ver ? `↻ v${ver} 업데이트 재시작` : "↻ 업데이트 재시작";
        if (updRestartBtn.textContent !== txt) updRestartBtn.textContent = txt;
        updDismissBtn.style.display = "inline-flex";
      }
    } else {
      updToast.classList.remove("show");
    }
    const domSel = document.documentElement
      ? document.documentElement.getAttribute("data-febeco-mode-sel")
      : null;
    if (domSel && modeButtons.has(domSel)) {
      selectedMode = domSel;
    }
    for (const [id, btn] of modeButtons.entries()) {
      const active = id === selectedMode;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-checked", active ? "true" : "false");
    }
    const compactLabel = badge.classList.contains("compact") ? "배지 확장" : "배지 아이콘만 보기";
    if (compactBtn.textContent !== compactLabel) compactBtn.textContent = compactLabel;
  };
  render();
  setInterval(render, 400);

  const attach = () => {
    if (document.documentElement) {
      document.documentElement.appendChild(host);
    }
  };
  if (document.documentElement) {
    attach();
  } else {
    document.addEventListener("DOMContentLoaded", attach, { once: true });
  }
})();
