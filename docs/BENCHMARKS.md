# Febeco Browser — 정량 벤치마크 & 병목 해결 기록

> **테스트 PC 사양**: Windows x64, `NVIDIA GeForce RTX 3080` (10,240 MB VRAM, CUDA DLL 있음 / TensorRT DLL 없음) + `Intel UHD Graphics 770`, Chrome 158.0.8127.109, Rust 1.100.1.

---

## 1. 바이너리 크기 · 메모리 · 하드웨어 감지

| 지표 | 실측값 | 비고 |
| :--- | :---: | :--- |
| `febeco.exe` 단일 바이너리 (`v0.2.2`) | **`2.14 MB`** | Python 0% · Node 0% · LTO strip |
| `FebecoSetup-0.2.2-x64.exe` 인스톨러 | **`2.99 MB`** | Inno Setup 6 LZMA2/max |
| `febeco.exe` MCP 구동 RAM (`WorkingSet64`) | **`7.32 ~ 9.12 MB`** | 11개 툴 활성 상태 |
| `febeco hw` GPU 티어 감지 시간 | **`2 ~ 3 ms`** | 외부 프로세스 미실행, 레지스트리+`LoadLibraryW` |
| AXTree `snapshot` 처리 속도 (`example.com`) | **`18 ~ 24 ms`** | `[ref=e1]` 압축 출력 |

---

## 2. 실전 무거운 미디어·뉴스 3종 A/B/C/D 벤치마크 (`v0.1.1`)
> 대상: `Wikipedia (Rust)` + `BBC News` + `The Verge` (2회 평균)

| 모드 | 3종 총 로딩 시간 | 기본 Chrome 대비 | 차단 요청 수 | `theverge.com` |
| :--- | :---: | :---: | :---: | :---: |
| **A. 기본 Chrome** | `7,450.0 ms` | 기준 | `0` | `4,139 ms` |
| **B. Febeco v0.1.0** (트래커 차단) | `4,425.5 ms` | **`+40.6%` 단축** | `12` | `1,687 ms` |
| **C. Febeco Turbo 순차** (DCL + 에셋 차단 + 파이프라이닝) | **`2,877.5 ms`** | **`+61.4%` 단축 (2.6배)** | **`389`** | **`547 ms` (7.6배)** |
| **D. Febeco Turbo 병렬** (3탭 동시) | **`1,661.0 ms`** | **`+77.7%` 단축 (4.5배)** | **`413`** | `588 ms` |

---

## 3. 네이버 · 유튜브 3종 `media_boost` 토글 실측 (`v0.2.1` → `v0.2.2`)
> 대상: `www.naver.com` + `news.naver.com` + `www.youtube.com` (3회 평균)

| 항목 | 순정 Chrome | Febeco `--media-boost` ON (`v0.2.2`) | 개선 폭 |
| :--- | :---: | :---: | :---: |
| **3종 총 로딩 (3회 평균)** | `2,713.3 ms` *(v0.2.1: `3,366.3 ms`)* | **`1,269.0 ms`** *(v0.2.1: `1,335.7 ms`)* | **`+53.2% ~ +60.3%` 단축** |
| **유튜브 (`www.youtube.com`)** | `1,816 ms` | **`532 ms`** | **`+70.7%` 단축 (3.4배)** |
| **네이버 메인 (`www.naver.com`)** | `274 ms` | **`157 ms`** | **`+42.7%` 단축** |

---

## 4. 유튜브 실제 영상 재생 17초 리소스 실측 (`v0.2.2`)
> 대상: `https://www.youtube.com/watch?v=aqz-KE-bpKQ` (Big Buck Bunny, `854x480`, 16.5~17.2초 실재생)

| 평가 지표 | 순정 Chrome | Febeco `--media-boost` ON (`v0.2.2`) | 개선 폭 |
| :--- | :---: | :---: | :---: |
| **GPU 점유율 (`nvidia-smi` RTX 3080)** | `17.2%` | **`10.8%`** | **`-37.2%` 절감** |
| **Chrome 전체 RAM (평균 / 피크)** | `1,211.1` / `1,259.5 MB` | **`1,053.9` / `1,084.1 MB`** | **`-157.2` / `-175.4 MB` (`-13.9%`)** |
| **Chrome 프로세스 수** | `17개` | **`14개`** | **`-3개`** |
| **Chrome 전체 CPU (평균 / 피크)** | `27.7%` / `98.0%` | **`22.8%` / `77.9%`** | **`-17.7%` / `-20.1%p` 절감** |
| **GPU 소비전력 (`nvidia-smi`)** | `33.2 W` | **`32.8 W`** | `-0.4 W` |
| **영상 첫 프레임 (`TTFF`)** | `1,968.8 ms` | **`1,464.3 ms`** | **`+25.6%` 빠름** |
| **네트워크 리소스 요청 수** | `107건` | **`27건`** | **`-74.8%` 감소** (광고·로깅 16건 차단) |
| **프레임 드랍률** | `0.0%` (`0/519`) | `0.6%` (`3/502`) | < 1% 정상 재생 |

---

## 5. 발견하고 해결한 핵심 병목 교훈 (다음 세션 필수 참고)

1. **`loadEventFired` + `wait_ready` 이중 대기**: YouTube(`DCL 528ms` vs `Load 1809ms`), The Verge(`DCL 406ms` vs `Load 4120ms`)에서 1~3.7초를 광고/픽셀 대기에 허비 → `Turbo`/`media_boost`에서 `Page.domContentEventFired` 조기 완료 + `/json/list` HTTP 재요청 제거로 해결.
2. **강제 D3D11/Zero-Copy 플래그의 콜드 셰이더 스파이크 (`v0.2.0` 역전 원인)**: `--enable-gpu-rasterization --enable-zero-copy --use-angle=d3d11`을 새 프로필에 강제하면 첫 실행에 2초대 셰이더 컴파일 스톨 발생 → 해당 플래그 제거 후 `--enable-quic`, `--enable-accelerated-video-decode`, 백그라운드 스로틀링 해제로 교체해 `+60.3%` 역전 성공.
3. **YouTube Ambient Mode(시네마틱 60fps 블러 캔버스)**: 재생 중 GPU 점유율의 상당 부분을 차지 → `media_boost` ON 시에만 `Page.addScriptToEvaluateOnNewDocument`로 `#cinematics` 숨김 처리해 GPU 점유율 `17.2% → 10.8%`(`-37.2%`) 절감.
4. **Windows Chrome 프로세스 메모리 상한**: `--process-per-site`, `--renderer-process-limit=3`, `--js-flags=--max-old-space-size=512`, `--disk-cache-size=67108864`로 프로세스 3개 & 피크 RAM 175MB 절감.
5. **TensorRT / CUDA / NVFP4·FP8 적용 위치 정리**:
   * 웹 렌더링·영상 디코딩 자체는 GPU 고정 하드웨어 디코더(NVDEC/QSV/VCN)가 최적.
   * TensorRT/CUDA/NVFP4(RTX 50)·FP8(RTX 40)·INT4(RTX 30)는 **향후 Pro DLL(`febeco_accel_pro.dll`)의 로컬 AI 추론(Gemma 화면 인지·선제 제안, 음성 STT)**에 적용.


---

## 6. GPU 직결 TensorRT-RTX 1.6.1 + CUDA 12.9.1 실측 (`v0.3.1`, RTX 3080)

| 모드 (1080p ~ 4K, 50회 중앙값) | 중앙값 (`total_ms`) | 최악값 | 비고 |
| :--- | :---: | :---: | :--- |
| **D3D11 Zero-Copy + TensorRT-RTX 1.6.1 + CUDA Graph** | **`0.55 ~ 1.93 ms`** | `4.53 ms` | `enqueueV3` GPU 추론 **`0.164 ms`**, `.febecoplan` 캐시 |
| **Zero-Copy + `FEBECO_NO_CUDA_GRAPH=1`** | `0.57 ~ 1.91 ms` | `6.64 ms` | 그래프 OFF 시 tail latency 증가 |
| **Host-Copy (`FEBECO_NO_INTEROP=1`, 1080p)** | `3.7 ~ 4.4 ms` | `8.8 ms` | CPU 복사 병목 |
| **Host-Copy (`FEBECO_NO_INTEROP=1`, 4K)** | `13 ~ 14 ms` | `21.4 ms` | Zero-Copy 대비 **7~25배 느림** |
| **DXGI Zero-Copy 텍스처 캡처 (300프레임)** | **`0.048 ms`** | `0.384 ms` | CPU Readback 0회 |
| **Rust 선제 제안 (`febeco-proactive`)** | **`0.0033 ms`** | — | GPU 추론과 CPU–GPU 동시 오버랩 |

---

## 7. GPU-First 고속 캡처 · Dirty-Rect Diff 실측 (`v0.4.0`, RTX 3080)

`febeco bench-capture --iters 5` (1920×1080 D3D11 공유 텍스처 → `febeco_accel_pro.dll` ABI v2.1 `accel-pro-gpu`):

| 캡처 모드 | 해상도 | 평균 지연 (`avg_ms`) | 비고 |
| :--- | :---: | :---: | :--- |
| **GPU Dirty-Rect Diff 적중 (`skip_if_unchanged`)** | `1280×720` | **`0.653 ms`** (`0 bytes`) | 변화 없는 프레임 즉시 스킵 (PNG 대비 **28배** 빠름) |
| **GPU 리사이즈 + WebP (`webp_w1280`)** | `1280×720` | **`4.44 ms`** | CUDA 다운스케일 + 내장 VP8L 인코더 (PNG 대비 **4.1배** 빠름) |
| **GPU 리사이즈 + JPEG (`jpeg_q82_w1280`)** | `1280×720` | **`6.93 ms`** | CUDA 다운스케일 + WIC JPEG 인코더 (PNG 대비 **2.6배** 빠름) |
| **GPU PNG (`png`)** | `1920×1080` | `18.36 ms` | 기존 Chrome CDP PNG(`50~150 ms`) 대비 대폭 단축 |

> 참고: 합성 테스트 패턴은 단색 영역이 많아 PNG가 극단적으로 작게 압축되지만, 실제 사진·영상·웹페이지에서는 `jpeg(q=82)` / `webp`가 PNG 대비 **75~90% 용량 절감** 효과를 냅니다.

### 실시간 4K AV1 YouTube 재생 실측 (`v0.3.3` / `v0.4.0`, RTX 3080)
- `3840×2160@30 AV1 (av01.0.12M.08)` 재생 시: 전체 시스템 **CPU `4.8%`** (브라우저 CPU `0%`), GPU `Video Decode` **`45.8%`** (NVDEC 하드웨어 오프로드), RTX 3080 SM `8~9%`, 온도 `41°C`, 전력 `92 W`, 드롭 프레임 `2 / 759` (`0.26%`).
- `febeco-browser.exe` 무콘솔 런처 `4.2 MB` + `febeco.exe` 데몬 `28.9 MB` (총 오버헤드 `~33 MB`).

---

## 8. MoE 자동 라우터 · Win32 물리 RAM 압축 실측 (`v0.6.0`)
- **`febeco-router` (MoE 자동 분류)**: `< 0.1 ms` 단위 테스트 검증 완료 (`Pure` 은행/결제/정부24 · `Media` YouTube/Twitch · `Social` Instagram/Threads/X/TikTok · `AgentTurbo` 격리 에이전트 탭).
- **Win32 `K32EmptyWorkingSet` 물리 RAM 압축 (`febeco bench-memory`)**:
  - 실행 중 브라우저+데몬 **13개 프로세스** 기준: `75.23 MB → 0.06 MB` (물리 Working Set **`75.16 MB` 즉시 회수**, 소요 시간 **`22.38 ms`**).
  - Auto MoE 모드에서 60초마다 유휴 에이전트 탭 동결 + 물리 RAM 압축 자동 수행, SNS 피드에서는 `IntersectionObserver`로 오프스크린 `<video>` 자동 일시정지·프리로드 해제.

---

## 9. v0.7.0 런칭 인프라·보안·격리 CI 실측 (test host)

> **테스트 호스트 사양**: test host (Ubuntu 24.04.5 LTS x86_64, 28 threads, 125 GiB RAM, Samsung SSD 980 PRO NVMe `ROTA=0` / 1,654 GB free, `rustc 1.100.1` / `cargo 1.100.1`, `CARGO_TARGET_DIR` on NVMe).

| 검증 항목 | 실측 결과 | 소요 시간 | 비고 |
| :--- | :---: | :---: | :--- |
| **Rust 워크스페이스 전체 테스트 (`cargo test --workspace --locked`)** | **`272 passed / 0 failed`** | 컴파일 `5.27 s` | 11개 크레이트 (live Chrome/플랫폼 전용 3건 ignored) |
| **`febeco` Linux x64 단일 바이너리 (`--release --locked`)** | **`2.8 MB`** | 빌드 `31.23 s` | `opt-level = "z"`, LTO, strip (NVMe 타깃) |
| **`febeco safety-check` (은행 이체 URL + 비밀번호, n=20)** | 중앙값 **`2.21 ms`** | 평균 `2.24 ms` (`2.12~2.74 ms`) | `decision: "require_approval"`, 평문 미노출(`[REDACTED_PASSWORD]`) |
| **`febeco safety-check` (계정 삭제 + 비밀번호, n=20)** | 중앙값 **`2.15 ms`** | 평균 `2.16 ms` (`2.05~2.31 ms`) | `decision: "blocked"`, 평문 미노출(`[REDACTED_PASSWORD]`) |
| **`febeco vault-status` (JSON 상태 조회, n=20)** | 중앙값 **`2.08 ms`** | 평균 `2.08 ms` (`1.98~2.17 ms`) | `ok: true`, `pii: "none"`, `schema_version: 1` |
| **`febeco hw` (하드웨어·플러그인 조회, n=20)** | 중앙값 **`2.05 ms`** | 평균 `2.05 ms` (`1.97~2.14 ms`) | 외부 프로세스 미실행, 정상 종료 |
| **`site/` Worker 테스트 (`node:24-alpine --network none`)** | **`21 / 21 PASS` (`fail 0`)** | **`144.23 ms`** | `site/src/index.js` + `extension/{content,collab-bridge}.js` `node --check` 포함 |
| **Chromium C-2 씬포크 검증 (`verify-thin-fork.sh`)** | **`118 / 118 PASS` (`FAIL=0`)** | **`1.03 s`** | `RESULT: 100% PASS`, 패치 표면 `11 / 30` 파일 예산 준수 |
| **릴리즈 매니페스트 무결성 (`verify-release-manifest.sh`)** | **`8 / 8 OK`** | `< 0.1 s` | `Cargo.toml`, `Cargo.lock`, `args.gn`, `series` 등 핵심 8종 SHA-256 검증 |

### 크레이트별 `cargo test --workspace --locked` 통과 내역 (총 272건)
- `febeco-launcher`: `56` · `febeco-engine`: `53` · `febeco-mcp`: `40` · `febeco-vault`: `27` · `febeco-daemon`: `25` · `febeco-safety`: `18` · `febeco-proactive`: `16` · `febeco-router`: `13` · `febeco-accel`: `10` · `febeco-hw`: `10` · `febeco-contracts`: `4`

---

## 10. v0.8.0 Empirical CPU/GPU Scaling, Compression & Architecture Fact-Check (test host)

> **테스트 호스트 사양**: test host (`Intel Core i9-10940X` 14C/28T, `125 GiB RAM`, `NVIDIA GeForce RTX 3080 10GB`, Ubuntu 24.04.5 LTS x86_64).

### 10.1 CPU 인코드 스레드 확장 곡선 (`1T → 14T → 28T → 42T`, 42프레임 배치)

| 워커 스레드 | WebP (`q75`) Wall | WebP FPS | WebP 호스트 CPU | SVT-AV1 AVIF (`p12`) Wall | SVT-AV1 FPS | SVT-AV1 호스트 CPU | 판정 |
| :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `1T` | `3,384.1 ms` | `12.4 fps` | `4.6%` (`128.2%` core) | `2,458.4 ms` | `17.1 fps` | `8.5%` (`238.5%` core) | 단일 스레드 기준 |
| `4T` | `905.2 ms` | `46.4 fps` | `15.5%` (`433.6%` core) | `653.7 ms` | `64.2 fps` | `18.2%` (`509.0%` core) | 선형 확장 |
| `8T` | `508.5 ms` | `82.6 fps` | `27.6%` (`773.4%` core) | `372.5 ms` | `112.8 fps` | `31.2%` (`872.6%` core) | 선형 확장 |
| **`14T` (Sweet Spot)** | **`291.1 ms`** | **`144.3 fps`** | **`50.2%`** (`1405.2%` core) | **`220.4 ms`** | **`190.6 fps`** | **`51.6%`** (`1443.7%` core) | **물리 코어 최적점 (`1T` 대비 `11.2~11.6×`)** |
| `20T` | `278.1 ms` | `151.0 fps` | `61.0%` (`1708.9%` core) | `219.1 ms` | `191.7 fps` | `62.6%` (`1752.9%` core) | HT 수확체감 시작 |
| `28T` | `241.3 ms` | `174.1 fps` | `76.9%` (`2151.9%` core) | `192.3 ms` | `218.4 fps` | `76.4%` (`2138.1%` core) | CPU +25%p 대비 이득 제한적 |
| `42T` | `242.4 ms` | `173.3 fps` | `84.0%` (`2350.7%` core) | `192.7 ms` | `218.0 fps` | `84.4%` (`2364.0%` core) | **오버섭스크립션 역전 (속도 저하)** |

> **결론**: 물리 코어 수인 **`14T`**가 성능/전력/헤드룸 최적점(`recommended_encode_threads <= 14`). `42T` 과할당은 컨텍스트 스위칭 경합으로 `28T`보다 오히려 느려집니다.

### 10.2 Multi-Chrome 풀 확장 곡선 (12 URLs 병렬 크롤링)

| 풀 크기 | 기동 (`boot_ms`) | 12 URLs 완료 (`wall_ms`) | 1 Chrome 대비 | 호스트 CPU | 총 RSS | OS 프로세스 | 판정 |
| :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `1 Chrome` | `117.0 ms` | `2,572.5 ms` | 기준 | `11.5%` | `3,114.7 MB` | `21` | 단일 IPC/네트워크 직렬화 병목 |
| **`2 Chromes`** | `245.9 ms` | **`1,804.0 ms`** | **`-29.9%` (최적)** | `17.2%` | `4,864.2 MB` | `35` | **권장 기본값 (`recommended_pool_size = 2`)** |
| `4 Chromes` | `510.8 ms` | `1,984.2 ms` | `-22.9%` (`2` 대비 저하) | `35.1%` | `7,603.8 MB` | `59` | 프로세스 경합으로 `2`보다 느려짐 |
| `6 Chromes` | `759.8 ms` | `2,351.3 ms` | `-8.6%` (`2` 대비 저하) | `16.5%` | **`10,343.4 MB` (`10.3 GB`)** | `83` | RAM 폭증 + 스케줄링 지연 |
| `8 Chromes` | `1,020.0 ms` | `1,725.7 ms` | `-32.9%` (`2` 대비 `-4.3%`) | `25.0%` | `12,906.5 MB` | `105` | 기동 1초·12.9 GB 소모 대비 실익 미미 |

### 10.3 동시성 아키텍처 비교: tmux 6-pane vs Warm 1-Chrome vs Warm 2-Chrome Pool (6 URLs)

| 방식 | 6 URLs 완료 (`wall_ms`) | tmux 대비 | 호스트 CPU | 메모리 (RSS) | 비고 |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **A. Cold 직렬 (건당 기동)** | `6,609.1 ms` | `0.72×` | `5.5%` | — | 매 요청 브라우저 재기동 |
| **B. tmux 6-pane 병렬 콜드** | `4,771.5 ms` | 기준 (`1.0×`) | `9.9%` | 6개 독립 인스턴스 | 최악 URL `4,652.6 ms` |
| **C. Warm 1-Chrome CDP 멀티플렉서 (6탭)** | `8,129.0 ms` | `0.59×` (역전) | `2.6%` | `977.3 → 2,343.6 MB` (`17` procs) | 단일 인스턴스 head-of-line 블로킹 (`8,126.7 ms`) |
| **D. Warm 2-Chrome Pool (6탭)** | **`2,258.0 ms`** | **`2.1×` 빠름** | `7.7%` | `4,760.1 MB` | Warm 1-Chrome 대비 **`3.6×` 빠름**, 최악 URL `2,257.3 ms` |

### 10.4 이미지 압축 실측 (CDP 캡처 vs SVT-AV1 AVIF vs Dirty-Rect vs libaom)

| 파이프라인 | 지연 (중앙값/실측) | 출력 크기 | CDP WebP (`q80`) 대비 | 판정 |
| :--- | :---: | :---: | :---: | :--- |
| **CDP PNG** | `86.02 ms` | `283.4 KB` | `+206.1%` 용량 | 무손실이지만 페이로드 과대 |
| **CDP JPEG (`q80`)** | `32.57 ms` | `146.1 KB` | `+57.8%` 용량 | 빠르나 압축률 열위 |
| **CDP WebP (`q80`)** | `99.46 ms` | `92.6 KB` | 기준 | 기존 기본값 |
| **ffmpeg WebP (`q75`)** | `81.11 ms` | `80.7 KB` | `-12.8%` 용량 | CDP WebP 대비 소폭 개선 |
| **SVT-AV1 AVIF (`p12`, `crf35`)** | **`41.97 ms`** | **`65.2 KB`** | **`2.37×` 빠름 · `-29.6%` 용량** | **전체 화면 스냅샷 최적** |
| **Dirty-Rect 15% + WebP (`q75`)** | `34.05 ms` | `12.2 KB` | `2.92×` 빠름 · `-86.8%` 용량 | 부분 변경 WebP |
| **Dirty-Rect 15% + SVT-AV1 (`p12`)** | **`23.75 ms`** | **`9.6 KB`** | **`4.19×` 빠름 · `-89.6%` 용량** | **증분 에이전트 비전 최적** |
| **libaom AVIF (`cpu-used=8`, `crf35`)** | **`406.99 ms`** | `42.2 KB` | `4.1×` 느림 · `-54.4%` 용량 | **실시간 사용 불가 (너무 느림)** |

### 10.5 AXTree Diff 함정과 해결책 (`backendDOMNodeId` 구조적 Diff)

| 표현 단계 | 크기 | 추정 토큰 | 비교 | 판정 |
| :--- | :---: | :---: | :---: | :--- |
| **Raw AXTree JSON (`4,865` nodes, CDP `154.64 ms`)** | `2,262.4 KB` (`2,262,368 B`) | `565,592` | 기준 | LLM 직접 투입 불가 |
| **Compact Snapshot (`640` lines)** | **`46.5 KB`** (`46,477 B`) | **`11,619`** | **`-97.9%` 절감** | 1차 직렬화 기준선 |
| **Naive Line Diff (`1,254` lines)** | **`94.8 KB`** (`94,788 B`) | **`23,697`** | Compact 대비 **`+103.9%` 폭증** | **함정**: 순번 `[ref=eN]` 밀림으로 전체 재출력 |

> **아키텍처 결론**: 텍스트 라인 diff는 동적 DOM 삽입/삭제 시 `[ref=eN]` 번호가 연쇄 시프트되어 오히려 원본 Compact보다 `+103.9%` 커집니다. **`backendDOMNodeId` 키 기반의 구조적 Diff**로 변경된 노드만 추출해야 합니다.

### 10.6 Linux Memory Guard 실측 (4탭 워크로드)

| 상태 / 기법 | 총 RSS | 프로세스 수 | 변화량 | 판정 |
| :--- | :---: | :---: | :---: | :--- |
| **기준 (4탭 활성)** | `3,530.0 MB` | `23` | 기준 | Linux 기준선 |
| **JS Purge 단독 (`Memory.forciblyPurgeJavaScriptMemory`, `724.7 ms`)** | `3,838.4 MB` | `23` | **`+308.4 MB` (역효과)** | glibc/PartitionAlloc 미반환으로 RSS 미감소 |
| **Idle Tab Discard (유휴 탭 폐기)** | **`2,623.4 MB`** | **`17` (`-6`)** | **`-906.6 MB` (`-25.7%`)** | **Linux 실제 물리 RSS 회수 핵심 메커니즘** |

### 10.7 Free (Pure Chrome CPU) vs Pro (RTX 3080 GPU) 아키텍처 분담표

| 워크로드 | Free (Pure Chrome CPU, 14C/28T) | Pro (RTX 3080 10GB GPU) | 승자 및 아키텍처 배치 |
| :--- | :--- | :--- | :--- |
| **단발성 스냅샷 인코딩 (1프레임 콜드)** | **SVT-AV1 `42.6 ms` (`63.7 KB`)** · WebP `80.7 ms` (`79.3 KB`) | H.264 NVENC **`470.0 ms`** (`118.8 KB`) · HEVC NVENC `472.3 ms` | **Free CPU 압승 (`11×` 빠름)** — 단발 스틸샷은 NVENC 세션 초기화 비용이 치명적 |
| **지속 스트림 인코딩 (120프레임)** | SVT-AV1 `294.7 ms` (`407.2 fps`), 호스트 CPU **`28.8%`** (`806.4%` core) | H.264 NVENC `477.7 ms` (`251.2 fps`), 호스트 CPU **`10.7%`** (`GPU ENC 21%`) | **Pro GPU 우위 (CPU `-63%` 절감)** — 장시간 원격 스트리밍·녹화 오프로드 |
| **Zero-Copy 화면 변화 감지 (Dirty-Rect Diff)** | CPU Readback + 소프트웨어 비교 (`10+ ms`) | **CUDA 공유 텍스처 Diff `0.65 ms`** (`0 bytes` 스킵) | **Pro GPU 압승** — 영속 Zero-Copy 컨텍스트 |
| **로컬 비전 AI 추론 (TensorRT / Gemma)** | CPU 추론 지연·발열 과다 | **TensorRT-RTX `0.55 ~ 1.93 ms`** (`enqueueV3 0.164 ms`, INT4/FP8/NVFP4) | **Pro GPU 전용** — 선제 제안·화면 인지 |
| **WebGL / 4K 영상 디코딩** | Headless 소프트웨어 (`no-webgl`, CPU `5.0~5.7%`) | **Vulkan WebGL (`ANGLE NVIDIA RTX 3080`, `60.4 fps`, CPU `4.7%`) + 4K AV1 NVDEC (`45.8%`, 브라우저 CPU `0%`)** | **Pro GPU 압승** — 미디어·3D 워크로드 오프로드 |

## 11. Live E2E Winners-Only Production Policy (test host, Chrome 159)

After wiring every candidate optimization into live `febeco mcp` + `febeco` CLI and measuring real E2E against `https://news.naver.com`, **only the empirically winning paths were promoted to defaults** and the one E2E loser (`CDP PNG -> ffmpeg SVT-AV1 subprocess`) was removed from the live hot path:

| Area | Empirical Winner (Applied as Default / Active) | Eliminated / Rejected Path | Live E2E Measured Proof |
|---|---|---|---|
| **MCP `snapshot`** | **Auto-delta (`delta=true` default, `backendDOMNodeId`-keyed)** — 1st call returns full snapshot; repeat calls return compact `+`/`-`/`~` delta (`delta=false` opts out) | Full re-dump on every turn / naive sequential `[ref=eN]` line diff (`+103.9%` explosion) | Full `49,612 B` (~12,403 tok) → Top-of-DOM insert delta **`152 B` (~38 tok, `-99.69%`)**; unchanged **`130 B` (`no visible changes`)** |
| **MCP `screenshot`** | **Chrome in-process `WebP q=80` default** + `skip_if_unchanged` (`0 B` skip) | External `ffmpeg` PNG→AVIF subprocess hop (`160.94 ms`, `72.28 KB` — slower + larger than in-process CDP WebP) & bloated default PNG (`221.50 KB`, `111.26 ms`) | **`63.88 KB` (`-71.2%` vs PNG), `90.58 ms` (`-18.6%` vs PNG, `-43.7%` vs ffmpeg AVIF)**; repeat skip **`0 B` (`76.28 ms`)** |
| **Multi-Chrome Pool** | **Warm 2-Chrome Pool (`recommended_pool_size`: `1` ≤4T, `2` 5–32T, cap `3`)** | Single-Chrome 6-tab contention (`8,129 ms`), `tmux` 6-pane cold boot (`4,771.5 ms`), 4–6 Chrome oversubscription (`1,984–2,351 ms`, `7.6–10.3 GB`) | **`1,804.0 ms` (`-29.9%` vs 1 Chrome), `2,258.0 ms` (`2.1×` faster than `tmux`)** |
| **CPU Thread Cap** | **Physical-core cap (`(logical_cpus / 2).clamp(1, 14)`)** | 42T oversubscription slowdown (`242.4 ms`, CPU `84%`) | **`14T` sweet spot**: 11.2–11.6× scaling at ~50% CPU |
| **Free vs Pro GPU** | **Free = 100% Pure Chrome (CPU)**; **Pro (`--pro-accel`) = in-process `libfebeco_accel_pro.so` (`dlopen`) + Linux Vulkan ANGLE + NVDEC** | Cold per-frame NVENC spawn (`470 ms`, 11× slower than CPU) | `febeco hw`: `probe_ms: 0`, RTX 3080 10 GB detected; `libfebeco_accel_pro.so` **`0.104 ms` infer / `3.35 ms` WebP / `1.18 ms` unchanged skip** (`accel-pro-gpu`) |
| **Linux Memory Guard** | **`/proc` RSS scanner + `1500 MB` idle-tab discard policy** | `Memory.forciblyPurgeJavaScriptMemory` alone (`3,530 → 3,838 MB`, saved `0 MB`) | Idle discard reclaims **`-906.6 MB (-25.7%)`**; `/proc` scan `4.1 ms` |
| **Ubuntu Packaging** | **`.deb` bundled `/etc/apparmor.d/febeco` + `postinst` reload** | `--no-sandbox` workaround on Ubuntu 24.04 | Native Chromium userns sandbox enabled cleanly |

### 11.1 Real X11 4K60 YouTube (`3840×2160` 60fps) Pro GPU Split (`DISPLAY=:0`, RTX 3080)

| Mode (6s window) | Dropped Frames | Drop % | Total CPU | GPU-Proc CPU | RTX 3080 Util | Power | RAM | WebGL |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| Pure Default (CPU) | 133 | 35.47% | 396.1% (14.2%) | 68.6% | 71.5% | 154.7 W | 2,798.5 MB | `ANGLE RTX 3080 OpenGL 4.5` |
| **Pro ANGLE-GL + GPU Raster (Desktop Winner)** | **1** | **0.27%** | **333.7% (11.9%)** | **31.8%** | **23.0%** | **110.2 W** | **2,720.3 MB** | **`ANGLE RTX 3080 OpenGL 4.5`** |
| Pro ANGLE-Vulkan (X11 Rejected) | 0 | 0.0% | 441.3% (15.8%) | 101.3% | 69.0% | 124.2 W | 2,872.5 MB | `no-webgl` (broken on X11) |

- **Applied Rule**: On Linux `--pro-accel`, interactive desktop sessions (`headless=false`) use **ANGLE-GL + GPU rasterization + accelerated video decode** (`-99.2%` drops, `-67.8%` GPU util, `-44.5 W`, `-15.8%` CPU, full WebGL), while headless sessions (`headless=true`) use **ANGLE-Vulkan** (the only headless mode exposing NVIDIA WebGL). Default (`pro_accel=false`) remains 100% vanilla Chrome.
