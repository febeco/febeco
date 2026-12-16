# Febeco — 로컬 우선 개인 데이터 플라이휠 (Personal Data Flywheel)

> **핵심 명제**: *"반복은 AI에게 맡기고, 화면은 내 취향대로."*  
> 브라우저는 사용자가 하루 중 가장 오래 머무는 맥락 공간이지만, 기존 생태계는 이 데이터를 광고 추적이나 중앙 클라우드 학습용으로 착취해 왔습니다. Febeco는 **백그라운드 AI 대리**와 **포그라운드 몰입**을 명확히 분리하고, 그 과정에서 발생하는 모든 맥락 데이터를 **로컬 기기(SQLite WAL Vault)** 에 축적해 오직 사용자 본인의 생산성과 취향 경험으로 되돌려주는 **로컬 우선 데이터 플라이휠**을 구축합니다.

---

## 1. 철학: 백그라운드 대리 vs 포그라운드 몰입

Febeco의 Dual-Pilot 구조는 브라우저 행동을 두 가지 상반된 모드로 구분합니다.

| 구분 | 백그라운드 AI 대리 (Background Delegation) | 포그라운드 몰입 (Foreground Immersion) |
| :--- | :--- | :--- |
| **주체** | AI 에이전트 (`Electric Cobalt` `#3B82F6`) | 사용자 (`Luminous Amber` `#F97316`) |
| **대상 활동** | 폼 입력, 영수증 정리, 가격·조건 비교, 예약, 반복 조회 | 영상(4K/스트리밍), SNS, 음악, 아티클, 문화·취향 탐색 |
| **UX 원칙** | 격리된 탭에서 조용히 수행, 민감 동작 직전 **Action Firewall** 승인(`Signal Mint` `#10B981`) | **Zero-Interruption** — 알림·사이드바·자동 개입 없이 순정 몰입 보호 |
| **플라이휠 목표** | 반복 업무의 **재사용 레시피(`ToolingRecipe`)** 자동화 및 실패율 감소 | 알고리즘 중독 대신 **내 기기 기반 취향 그래프** 및 Media/Social MoE 최적화 |

### 왜 이 분리가 중요한가?
1. **몰입 보호가 양질의 취향 신호를 만든다**: AI가 영상·SNS 화면에 불쑥 끼어들면 사용자의 자연스러운 체류 리듬이 깨집니다. 포그라운드를 순정 그대로 지킬수록 진짜 몰입과 단순 이탈을 정확히 구분할 수 있습니다.
2. **반복 대리가 개인 도구를 낳는다**: 백그라운드에서 두세 번 이상 반복된 위임 작업은 곧바로 재사용 가능한 개인 미니툴(`tooling_recipes`)로 승격되어, 다음번에는 LLM 호출 비용과 지연 시간 없이 즉시 실행됩니다.

---

## 2. 4대 데이터 축 (Four Data Axes)

로컬 Vault(`docs/schema/local_context_vault.sql`)는 개인의 브라우징 삶을 다음 4개의 구조화된 축으로 기록합니다.

### 축 1. 맥락 세션 & 체류 리듬 (`context_sessions`)
- 브라우저 사용을 단일 URL 히스토리가 아니라 **작업/휴식 세션 단위**로 묶습니다.
- 기록 요소: `pilot_mode`(`foreground_human` / `background_agent` / `dual_pilot`), 라우터가 선택한 `expert_kind`(`pure` / `media` / `social` / `agent_turbo`), 주요 카테고리, 동시 활성 탭 수, 시작·종료 시각.
- 활용: 시간대별 집중·휴식 패턴 파악, 비활성 탭 자동 정리(`MemoryGuard`) 기준 보정.

### 축 2. 취향 전이 그래프 (`taste_transitions`)
- 사용자가 어떤 주제·콘텐츠에서 다음 주제로 자연스럽게 이동하는지 방향성 그래프로 기록합니다.
- 기록 요소: `from_category -> to_category`, 익명화된 로컬 호스트 해시(`from_host_hash`, `to_host_hash`), 전이 유형(`organic_click`, `tab_switch`, `recommendation`, `search`, `agent_handoff`), 직전 체류 시간(`dwell_before_ms`).
- 활용: 추천 알고리즘에 휘둘린 이탈(`recommendation` + 짧은 체류)과 자발적 탐구(`organic_click`/`search` + 깊은 체류)를 구분.

### 축 3. 집중·몰입 시그널 (`attention_signals` & `v_category_immersion_score`)
- 포그라운드 몰입의 질을 정량화하는 온디바이스 지표입니다.
- 기록 요소: `active_dwell_ms`(능동 체류), `passive_dwell_ms`(배경/비활성 체류), `media_play_ms`(미디어 재생), `scroll_depth_pct`(스크롤 깊이), `interaction_count`, `interruption_count`(방해·전환 횟수).
- 파생 뷰 `v_category_immersion_score`: 카테고리별 능동 체류 비율, 미디어 몰입, 스크롤 깊이, 방해 패널티를 종합해 `0~100` 몰입 점수를 로컬 SQLite에서 즉시 산출합니다.

### 축 4. 위임 이벤트 & 자동화 레시피 (`delegation_events`, `tooling_recipes`)
- 백그라운드 AI 대리의 실행 이력과 검증된 자동화 절차를 저장합니다.
- `delegation_events`: 실행 상태(`queued` → `running` → `needs_human` → `approved` → `completed`/`failed`), **Action Firewall 결정**(`auto_allowed`, `human_approved`, `human_denied`, `not_required`), 스텝 수, 소요 시간(`elapsed_ms`), 추정 절감 시간(`saved_estimate_ms`).
- `tooling_recipes`: 반복되는 위임을 구조화된 스텝(`steps_json`)과 입력 스키마(`input_schema_json`)로 저장하고 성공률(`success_count / run_count`) 및 평균 소요 시간을 추적합니다.

---

## 3. 3-Tier 프라이버시 경계 (3-Tier Privacy Boundary)

Febeco는 코드 레벨(`crates/febeco-contracts/src/context_vault.rs`)과 스키마 레벨(`privacy_tier CHECK (privacy_tier IN (0, 1, 2))`) 모두에서 데이터 유출 경계를 강제합니다.

| Tier | 명칭 | 포함 데이터 | 저장 위치 & 이동 규칙 |
| :--- | :--- | :--- | :--- |
| **Tier 0** | `LocalRaw` (기기 전용 원시 데이터) | 원문 URL 경로·쿼리, 폼 입력 리터럴, 쿠키·세션, 개인 식별자(이메일·계좌·전화번호), 로컬 인트라넷 호스트, 스크린샷 | **절대 기기 밖 반출 금지**. 로컬 암호화/WAL SQLite 및 OS 키체인에만 보관. |
| **Tier 1** | `LocalDerived` (로컬 파생 개인 모델) | 카테고리 몰입 점수, 해시된 도메인 간 취향 전이, 개인화 `ToolingRecipe` 및 실행 통계 | 기본 **로컬 전용**. 향후 사용자가 명시적으로 활성화한 **종단간 암호화(E2EE) 개인 키 기반 기기 간 동기화**에만 선택 허용. |
| **Tier 2** | `AnonymizedShareable` (비식별 구조 패턴) | `ToolingRecipe::to_anonymized_pattern()`으로 변환된 구조 패턴 — 개인 ID, 리터럴 값, 이메일/토큰, 사설 호스트, 경로·쿼리 완전 제거 | 기본 **비활성(Opt-out)**. 사용자가 레시피 공유나 브라우저 최적화 기여에 **명시적 옵트인**할 때만 직렬화·전송 허용. |

### 구조적 안전장치
- **타입 레벨 분리**: `ToolingRecipe`(Tier 1)는 외부 공유 API에 직접 직렬화하지 않고, 반드시 `to_anonymized_pattern()`을 거쳐 `AnonymizedToolingPattern`(Tier 2)으로 변환해야 합니다.
- **사설 네트워크 마스킹**: `localhost`, `*.local`, `*.internal`, 사설 IP 등은 익명화 시 일괄 `<private_host>`로 치환됩니다.
- **리터럴 값 소거**: 레시피 스텝에 포함된 이메일·URL·토큰·텍스트 리터럴은 원문이 삭제되고 추상 형태(`redacted_email`, `redacted_secret` 등)만 남깁니다.

---

## 4. 파생 제품 로드맵 (Derived Product Roadmap)

로컬 Context Vault가 축적될수록 별도 클라우드 종속 없이 다음 제품 기능이 자연스럽게 확장됩니다.

1. **Phase 1 — Local Context Vault & Adaptive MoE (현재 기반)**
   - SQLite WAL 스키마(`local_context_vault.sql`) 및 Rust 계약(`febeco-contracts::context_vault`) 정립.
   - `v_category_immersion_score`를 기반으로 Media/Social/Pure MoE 라우팅 및 알림 억제 임계치 자동 튜닝.
2. **Phase 2 — Personal Tooling Studio & Proactive Local Gemma**
   - `delegation_events`에서 3회 이상 반복된 백그라운드 작업을 감지해 온디바이스 Gemma가 *"이 작업을 개인 레시피로 저장할까요?"* 선제 제안.
   - `"헤이 페베코"` 음성 호출이나 단축키로 즉시 실행되는 나만의 미니툴 라이브러리 제공.
3. **Phase 3 — Local Taste Graph & Cultural Digest**
   - 플랫폼 추천 피드에 종속되지 않고, 내 기기의 `taste_transitions` + `v_category_immersion_score`를 바탕으로 주간 취향 리포트·읽을거리·영상 아카이브를 로컬에서 생성.
4. **Phase 4 — E2EE Multi-Device Sync & Opt-in Recipe Exchange**
   - Tier 1 데이터의 사용자 소유 키 기반 E2EE 동기화(데스크톱 ↔ 노트북).
   - Tier 2 `AnonymizedToolingPattern` 기반의 프라이버시 안전 커뮤니티 레시피 마켓플레이스(명시적 옵트인 참여자 전용).
