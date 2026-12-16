// Runs in the page's main world, where the engine sets window.__FEBECO_COLLAB_STATUS__
// and window.__FEBECO_EXPERT__. Mirrors status/expert to DOM attributes and syncs
// explicit Dual-Pilot control handoff ("user" / "ai") back to window.__FEBECO_CONTROL__.
// Also mirrors the Action Firewall state (window.__FEBECO_FIREWALL__ =
// { decision: "require_approval" | "blocked" | "safe", summary }) to data-febeco-firewall,
// after reducing it to a fixed decision token and a short plain-text summary.
(() => {
  if (window.top !== window.self) return;

  const COLLAB_ATTR = "data-febeco-collab";
  const EXPERT_ATTR = "data-febeco-expert";
  const CONTROL_ATTR = "data-febeco-control";
  const FIREWALL_ATTR = "data-febeco-firewall";
  const MODE_REQ_ATTR = "data-febeco-mode-req";
  const MODE_SEL_ATTR = "data-febeco-mode-sel";
  const UPDATE_ATTR = "data-febeco-update";
  const UPDATE_REQ_ATTR = "data-febeco-update-req";
  const FIREWALL_DECISIONS = { require_approval: true, blocked: true };
  const FIREWALL_SUMMARY_MAX = 200;
  const VALID_MODES = { auto: true, pure: true, media: true, social: true, turbo: true };

  // Returns a sanitized copy, null to clear, or undefined to leave the attribute alone.
  const sanitizeFirewall = (raw) => {
    if (raw === undefined) return undefined;
    if (raw === null || typeof raw !== "object") return null;
    const decision = typeof raw.decision === "string" ? raw.decision : "";
    if (!Object.hasOwn(FIREWALL_DECISIONS, decision)) return null;
    const summary = typeof raw.summary === "string" ? raw.summary.slice(0, FIREWALL_SUMMARY_MAX) : "";
    return { decision, summary };
  };

  const sync = () => {
    const root = document.documentElement;
    if (!root) return;

    // 1. User explicit button click in isolated world takes precedence over engine status.
    const domControl = root.getAttribute(CONTROL_ATTR);
    if (domControl === "user" || domControl === "ai") {
      if (window.__FEBECO_CONTROL__ !== domControl) {
        window.__FEBECO_CONTROL__ = domControl;
        if (domControl === "user") {
          window.__FEBECO_COLLAB_STATUS__ = { mode: "needs_human", label: "내 제어 중" };
        } else {
          window.__FEBECO_COLLAB_STATUS__ = { mode: "working", label: "AI 제어 중" };
        }
      }
    }

    // 2. Mirror engine collab status to DOM.
    const status = window.__FEBECO_COLLAB_STATUS__;
    if (status) {
      const next = JSON.stringify(status);
      if (root.getAttribute(COLLAB_ATTR) !== next) root.setAttribute(COLLAB_ATTR, next);
    }

    // 3. Mirror active MoE expert to DOM.
    const expert = window.__FEBECO_EXPERT__;
    if (expert !== undefined && expert !== null) {
      const next = typeof expert === "string" ? expert : JSON.stringify(expert);
      if (root.getAttribute(EXPERT_ATTR) !== next) root.setAttribute(EXPERT_ATTR, next);
    } else if (root.hasAttribute(EXPERT_ATTR)) {
      root.removeAttribute(EXPERT_ATTR);
    }

    // 3b. Forward user mode-picker request from isolated world to daemon main world,
    //     and mirror daemon's active mode selection back to DOM.
    const rawReq = root.getAttribute(MODE_REQ_ATTR);
    if (rawReq) {
      root.removeAttribute(MODE_REQ_ATTR);
      let reqMode = rawReq.trim().toLowerCase();
      if (reqMode.startsWith("{")) {
        try {
          const parsed = JSON.parse(rawReq);
          reqMode = typeof parsed.mode === "string" ? parsed.mode.trim().toLowerCase() : "";
        } catch (_) {
          reqMode = "";
        }
      }
      if (Object.hasOwn(VALID_MODES, reqMode)) {
        window.__FEBECO_MODE_REQ__ = reqMode;
        window.__FEBECO_MODE_SEL__ = reqMode;
      }
    }
    const modeSel = window.__FEBECO_MODE_SEL__;
    if (typeof modeSel === "string" && Object.hasOwn(VALID_MODES, modeSel)) {
      if (root.getAttribute(MODE_SEL_ATTR) !== modeSel) root.setAttribute(MODE_SEL_ATTR, modeSel);
    }

    // 3c. Only mirror ready/applying update banner to webpage & forward restart click.
    const updReq = root.getAttribute(UPDATE_REQ_ATTR);
    if (updReq === "restart") {
      root.removeAttribute(UPDATE_REQ_ATTR);
      window.__FEBECO_UPDATE_REQ__ = "restart";
    }
    const upd = window.__FEBECO_UPDATE__;
    if (upd && (upd.state === "ready" || upd.state === "applying")) {
      const next = JSON.stringify({ state: upd.state, latest: upd.latest || "" });
      if (root.getAttribute(UPDATE_ATTR) !== next) root.setAttribute(UPDATE_ATTR, next);
    } else if (root.hasAttribute(UPDATE_ATTR)) {
      root.removeAttribute(UPDATE_ATTR);
    }

    // 4. Mirror Action Firewall state. Independent of Dual-Pilot control: a pending
    //    approval or block stays visible whoever holds control.
    let firewall;
    try {
      firewall = sanitizeFirewall(window.__FEBECO_FIREWALL__);
    } catch (_) {
      firewall = null;
    }
    if (firewall === null) {
      if (root.hasAttribute(FIREWALL_ATTR)) root.removeAttribute(FIREWALL_ATTR);
    } else if (firewall !== undefined) {
      const next = JSON.stringify(firewall);
      if (root.getAttribute(FIREWALL_ATTR) !== next) root.setAttribute(FIREWALL_ATTR, next);
    }
  };

  sync();
  setInterval(sync, 350);
})();
