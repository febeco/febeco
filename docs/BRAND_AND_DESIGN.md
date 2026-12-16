# Febeco (페베코) — 브랜드 · 디자인 · 경쟁 분석 문서

## 1. 경쟁 서비스 조사 요약 (2026-12 기준)

세 서비스 모두 **AI 에이전트가 사용자의 실제 로그인 세션을 그대로 활용**하도록 만든 Chromium 기반 로컬 브라우저입니다.

| 구분 | Aside (`aside.com`) | 에고 브라우저 (`ego-lite`) | BrowserOS neo | **Febeco (목표)** |
| :--- | :--- | :--- | :--- | :--- |
| **라이선스** | 상용 (Free/$20/$200) | 오픈소스 (MIT) | 오픈소스 (무료) | 오픈코어 + Pro DLL/AI |
| **핵심 강점** | 비밀번호 볼트, 루틴 스케줄링 | Task Space 격리, JS 배치 | MCP 네이티브, 콕핏, 리플레이 | **초경량 Rust 코어 + 순정 기본값 토글 + 오로라 오브 + 로컬 Gemma 선제 제안 + `"헤이 페베코"` 음성** |

---

## 2. 브랜드 코어 (Brand Core)

* **브랜드명**: **Febeco** (국문: **페베코**, 워드마크: `febeco`)
  * 중복 검증 결과: IT · 소프트웨어 · AI · 브라우저 · MCP · 앱스토어 · 국내 서비스 **전 분야 0건 (클린)**.
* **어원**: **Fe**(Fast / Fetch) + **Be**(Browser / Beside) + **Co**(Co-pilot)
* **음성 호출어 (Wake Word)**: `"헤이 페베코"` / `"Hey Febeco"` (`P/F - B - K` 3연속 파열음으로 오인식 최소화)
* **슬로건**:
  * EN: `Say it. Your browser does it.`
  * KR: `말하면, 내 브라우저가 대신합니다.`

---

## 3. 비주얼 아이덴티티 & 에셋

* **로고 & 앱 아이콘 시안**: `assets/brand/febeco_brand_identity_sheet.jpg`
* **브라우저 UI & Voice HUD 목업**: `assets/brand/febeco_browser_ui_mockup.jpg`
* **오로라 리퀴드 오브 원화** (`sonbal` 확정안 기반): `assets/brand/aurora_orb_source.png`
* **Windows 아이콘**: `assets/febeco.ico` (256/128/64/48/32/16px 멀티 사이즈)

### 듀얼 파일럿 컬러 시스템
| 역할 | 컬러명 | HEX | 용도 |
| :--- | :--- | :--- | :--- |
| 다크 베이스 | Deep Obsidian | `#0B0D12` | 다크모드 메인 UI |
| 라이트 베이스 | Warm Off-White | `#FAF9F6` | 라이트모드 · 랜딩 |
| 에이전트 액센트 | Electric Cobalt | `#3B82F6` | AI 에이전트 활성 탭 · 실행 중 |
| 사용자 액센트 | Luminous Amber | `#F97316` | 사용자 탭 · 승인 요청 |
| 승인 완료 | Signal Mint | `#10B981` | Action Firewall 승인 · 완료 |

### 참조할 기존 오로라 오브 UI 자산 (`C:\Workspace\sonbal`)
* `C:\Workspace\sonbal\design\orb_mockups\aurora\` (`index.html`, `aurora.css`, `engine.js`, `motion.js` — 20상태, 6시나리오)
* `C:\Workspace\sonbal\demo\desktop_orb\web\` (`orb.html`, `orb.css`, `orb.js`, `motion.js`, `renderer.js`, `assets/aurora.tex.js`, `Pretendard.woff2`)
