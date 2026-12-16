(() => {
  const updPill = document.getElementById("upd-pill");
  const febecoVer = document.getElementById("febeco-ver");
  const chromiumVer = document.getElementById("chromium-ver");
  const updMessage = document.getElementById("upd-message");
  const updBtn = document.getElementById("upd-btn");

  const optinToggle = document.getElementById("optin-toggle");
  const proPill = document.getElementById("pro-pill");
  const proPluginStatus = document.getElementById("pro-plugin-status");
  const proGpuStatus = document.getElementById("pro-gpu-status");
  const proGpuName = document.getElementById("pro-gpu-name");
  const proRulesVer = document.getElementById("pro-rules-ver");
  const proKeyHint = document.getElementById("pro-key-hint");
  const proForm = document.getElementById("pro-form");
  const proInput = document.getElementById("pro-input");
  const proClearBtn = document.getElementById("pro-clear-btn");
  const proMessage = document.getElementById("pro-message");

  const uaMatch = /Chrom(?:e|ium)\/([0-9.]+)/.exec(navigator.userAgent);
  chromiumVer.textContent = uaMatch ? `Chromium ${uaMatch[1]}` : "Chromium";

  let currentUpdate = null;

  const renderUpdate = () => {
    const u = window.__FEBECO_UPDATE__;
    currentUpdate = u && typeof u === "object" ? u : null;
    if (!currentUpdate) return;

    if (typeof currentUpdate.current === "string") {
      febecoVer.textContent = `v${currentUpdate.current}`;
    }
    const latest = typeof currentUpdate.latest === "string" ? `v${currentUpdate.latest}` : "";
    const state = typeof currentUpdate.state === "string" ? currentUpdate.state : "idle";
    const msg = typeof currentUpdate.message === "string" ? currentUpdate.message : "";

    updPill.className = "pill";
    updBtn.className = "btn primary";
    updBtn.disabled = false;

    if (state === "checking") {
      updPill.textContent = "확인 중...";
      updMessage.textContent = "최신 Febeco + Chromium 릴리즈를 확인하고 있습니다...";
      updBtn.textContent = "업데이트 확인 중...";
      updBtn.disabled = true;
    } else if (state === "downloading") {
      updPill.textContent = latest ? `${latest} 다운로드 중` : "다운로드 중";
      updMessage.textContent = msg || `${latest} 설치 파일을 내려받고 SHA-256 무결성을 검증 중입니다...`;
      updBtn.textContent = "다운로드 중...";
      updBtn.disabled = true;
    } else if (state === "ready") {
      updPill.className = "pill ready";
      updPill.textContent = latest ? `${latest} 준비 완료` : "업데이트 준비 완료";
      updMessage.textContent = `${latest} 검증이 완료되었습니다. 아래 버튼을 누르면 열린 탭을 유지한 채 최신 버전으로 재시작합니다.`;
      updBtn.className = "btn ready";
      updBtn.textContent = latest ? `↻ ${latest} 지금 재시작해서 업데이트` : "↻ 지금 재시작해서 업데이트";
    } else if (state === "applying") {
      updPill.className = "pill ready";
      updPill.textContent = "적용 중...";
      updMessage.textContent = "업데이트를 적용하고 브라우저를 재시작하고 있습니다...";
      updBtn.className = "btn ready";
      updBtn.textContent = "재시작하여 업데이트 적용 중...";
      updBtn.disabled = true;
    } else if (state === "up_to_date") {
      updPill.className = "pill ok";
      updPill.textContent = "최신 버전";
      updMessage.textContent = msg || "현재 최신 버전의 Febeco Browser를 사용 중입니다.";
      updBtn.textContent = "업데이트 다시 확인";
    } else if (state === "error") {
      updPill.className = "pill err";
      updPill.textContent = "확인 실패";
      updMessage.textContent = msg || "업데이트 서버에 연결하지 못했습니다.";
      updBtn.textContent = "업데이트 다시 시도";
    } else {
      updPill.textContent = "자동 확인";
      updBtn.textContent = "업데이트 확인";
    }
  };

  const renderSettings = () => {
    const st = window.__FEBECO_SETTINGS__;
    if (!st || typeof st !== "object") return;
    if (typeof st.telemetry_opt_in === "boolean" && optinToggle.checked !== st.telemetry_opt_in) {
      optinToggle.checked = st.telemetry_opt_in;
    }
    if (st.pro_active) {
      proPill.className = "pill pro";
      proPill.textContent = st.pro_plan ? `★ PRO (${st.pro_plan})` : "★ PRO 활성";
      proClearBtn.classList.remove("hidden");
    } else {
      proPill.className = "pill";
      proPill.textContent = "Free";
      proClearBtn.classList.add("hidden");
    }
    proGpuName.textContent = st.gpu_name || "-";
    if (!st.pro_active) {
      proGpuStatus.textContent = "Pro 전용";
    } else if (st.pro_gpu_active) {
      proGpuStatus.textContent = "활성";
    } else {
      proGpuStatus.textContent = "GPU 미감지 (CPU 모드)";
    }
    if (st.pro_plugin_loaded) {
      proPluginStatus.textContent = "사용 중";
    } else if (!st.pro_plugin_supported) {
      proPluginStatus.textContent = "NVIDIA 전용 · 이 GPU는 기본 GPU 가속 사용";
    } else if (st.pro_plugin_installed) {
      proPluginStatus.textContent = "설치됨 (대기)";
    } else {
      proPluginStatus.textContent = st.pro_active ? "미설치 (인증 시 자동 설치)" : "미설치";
    }
    proRulesVer.textContent = st.pro_rules_version || "-";
    proKeyHint.textContent = st.pro_key_hint || "없음";
    if (typeof st.message === "string" && st.message) {
      proMessage.textContent = st.message;
    }
  };

  updBtn.addEventListener("click", () => {
    const st = currentUpdate && currentUpdate.state;
    if (st === "ready") {
      window.__FEBECO_UPDATE_REQ__ = "restart";
      updBtn.disabled = true;
      updBtn.textContent = "재시작하여 업데이트 적용 중...";
    } else if (st !== "checking" && st !== "downloading" && st !== "applying") {
      window.__FEBECO_UPDATE_REQ__ = "check";
      updPill.textContent = "확인 중...";
      updBtn.disabled = true;
      updBtn.textContent = "업데이트 확인 중...";
    }
  });

  optinToggle.addEventListener("change", () => {
    window.__FEBECO_SETTINGS_REQ__ = JSON.stringify({
      action: "telemetry",
      enabled: optinToggle.checked,
    });
  });

  proForm.addEventListener("submit", (e) => {
    e.preventDefault();
    const key = proInput.value.trim();
    if (key.length < 12) {
      proMessage.textContent = "유효한 Pro 라이선스 키(12자 이상)를 입력해 주세요.";
      return;
    }
    window.__FEBECO_SETTINGS_REQ__ = JSON.stringify({ action: "activate_pro", key });
    proInput.value = "";
    proMessage.textContent = "Pro 라이선스를 서버에서 검증하고 있습니다...";
  });

  proClearBtn.addEventListener("click", () => {
    window.__FEBECO_SETTINGS_REQ__ = JSON.stringify({ action: "clear_pro" });
    proMessage.textContent = "Pro 라이선스를 해제하고 있습니다...";
  });

  const tick = () => {
    renderUpdate();
    renderSettings();
  };
  tick();
  setInterval(tick, 350);
})();
