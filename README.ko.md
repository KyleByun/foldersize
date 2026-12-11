# FolderSize

Rust 와 [egui](https://github.com/emilk/egui) / eframe 로 만든 **폴더 용량 분석기**입니다.
디스크 공간이 어디로 사라지는지 한눈에 보여줍니다. 용량 막대가 있는 폴더 트리, 파일 종류별
차트, 탐색기 형태의 파일 목록을 Windows / macOS / Linux 에서 모두 사용할 수 있습니다.

English documentation: **[README.md](README.md)**

![폴더 트리와 파일 종류 차트](docs/screenshot-chart.png)

## 기능

**왼쪽: 폴더 트리**
- 폴더별 재귀 용량을 계산해 큰 순서로 정렬합니다.
- `▶` 화살표를 클릭하면 폴더가 열리고, 안에 있는 하위 폴더와 파일의 용량이 표시됩니다.
- 모든 행에 상위 폴더 대비 비율을 나타내는 용량 막대, 정확한 용량(`213 KB`, `1.4 GB`),
  같은 값을 백분율로 표시합니다.
- 스캔 결과가 실시간으로 채워지므로 스캔 중에도 빈 화면을 보지 않습니다.
- 하위 폴더는 병렬로 계산합니다(최상위 폴더마다 워커 스레드). 심볼릭 링크/정션은 따라가지
  않으므로 순환 구조에서도 멈추지 않습니다.

**오른쪽: Chart 탭**
- 선택한 폴더의 내용을 파일 종류별로 묶어 도넛 차트로 보여줍니다.
  문서, 이미지, 동영상, 오디오, 코드, 압축, 시스템, 기타.
- 차트 조각에 마우스를 올리면 가운데에 해당 종류의 이름과 용량이 표시됩니다.
  범례에는 모든 종류의 용량과 비율이 나열됩니다.
- **종류를 클릭**하면(조각 또는 범례 행) 해당 종류의 파일 목록이 열립니다. 차트가 위로
  올라가고 그 아래에 가장 큰 파일부터 폴더 경로, 용량 막대, 정확한 용량이 표시됩니다.
  `✕` 버튼(또는 `Esc`)을 누르면 목록이 닫히고 차트가 다시 가운데로 돌아옵니다.

**오른쪽: Files 탭**
- 선택한 폴더의 내용을 탐색기처럼 표시합니다: 이름, 종류, 용량 막대, 정확한 용량.
- 행을 클릭하면 해당 항목을 선택하고, 폴더를 더블클릭하면 트리에서 열립니다.

**인덱스 캐시 (같은 폴더를 다시 열 때 즉시 표시)**
- 스캔한 폴더마다 인덱스 파일을 만들어 두므로, 같은 폴더를 다시 열 때 디스크를 다시
  훑지 않고 트리가 바로 표시됩니다.
- *Rescan*(`F5`)은 항상 폴더를 다시 읽고 인덱스를 갱신합니다.
- 툴바의 *Clear index* 로 캐시를 삭제할 수 있고, 상태 표시줄에 현재 내용이 인덱스에서 온
  것인지(`Index · 4분 전`) 새로 스캔한 것인지, 그리고 캐시 위치가 표시됩니다.
- 캐시 위치: `%LOCALAPPDATA%\FolderSize\index`,
  `~/Library/Caches/FolderSize/index`, `~/.cache/foldersize/index`.
  `FOLDERSIZE_INDEX_DIR` 환경 변수로 변경할 수 있습니다.

**우클릭 메뉴 (폴더/파일에서 오른쪽 버튼)**

| 항목 | 동작 |
| --- | --- |
| **Compress** | 항목 옆에 `.zip` 을 만듭니다(Deflate, 폴더 포함). |
| **Edit** | 시스템 텍스트 편집기로 엽니다. Windows 는 메모장, macOS 는 TextEdit, Linux 는 기본 연결 프로그램. |
| **Rename** | 이름 변경 대화상자. 빈 이름, 슬래시, 이미 있는 이름은 거부합니다. |
| **Delete** | 휴지통으로 이동합니다(확인 대화상자 표시). |
| **Properties** | OS 기본 속성 창을 엽니다. Windows 는 탐색기 속성 시트, macOS 는 Finder 정보 창. Linux 는 표준 창이 없어 앱 내부 창으로 정보를 보여줍니다. |
| **Copy to folder…** | 대상 폴더를 골라 그곳으로 복사합니다. |

**드래그 앤 드롭**
- 트리나 Files 탭의 행을 폴더 행 위로 끌어다 놓으면 그 폴더로 **복사**합니다(대상이
  강조되고, 끌고 있는 항목이 커서를 따라옵니다). 이름이 겹치면 ` (2)` 가 붙습니다.
- 탐색기/Finder 에서 창으로 끌어온 파일도 커서 아래 폴더(또는 선택한 폴더)로 복사됩니다.
- 창 밖으로 끌어내는 동작은 egui/eframe 이 지원하지 않으므로 *Copy to folder…* 를 사용하세요.

**왼쪽 아래: 드라이브**
- 마운트된 드라이브/볼륨별 사용량과 전체 용량을 막대로 보여줍니다.
- 드라이브를 클릭하면 그 마운트 지점이 맨 위 폴더가 됩니다.
- *Drives* 머리글의 화살표(또는 머리글)를 클릭하면 이 영역을 접거나 펼 수 있습니다.

**그 밖에**
- 라이트/다크 테마(`Ctrl+D`), `F5` 다시 스캔, `Ctrl+1` / `Ctrl+2` 탭 전환.
- 한글/일본어/중국어 폴더 이름이 정상적으로 표시됩니다(시스템 CJK 폰트를 자동으로 찾아
  사용하며, `FOLDERSIZE_FONT` 환경 변수로 직접 지정할 수 있습니다).
- 시작 폴더 지정: `foldersize "D:\Projects"`.

![Files 탭](docs/screenshot-files.png)

차트에서 종류를 클릭하면 해당 파일 목록이 열립니다:

![종류별 파일 목록](docs/screenshot-drilldown.png)

## 빌드와 실행

준비물: [Rust](https://rustup.rs) 1.89 이상 (egui 0.31, `zip`, `trash`).

```bash
cargo run --release -- "D:\Projects"     # Windows
cargo run --release -- ~/Pictures        # macOS / Linux
```

단독 실행 파일 만들기:

```bash
cargo build --release
# Windows: target\release\foldersize.exe
# macOS / Linux: target/release/foldersize
```

### macOS 앱 번들

Mach-O 실행 파일을 더블클릭하면 앱이 아니라 터미널이 열립니다. Finder 가 앱으로 인식하려면
`Info.plist` 를 담은 `.app` 번들이 필요합니다. `make-app.sh` 가 릴리스 바이너리를
`dist/FolderSize.app` 으로 묶어 줍니다:

```bash
./make-app.sh                 # 빌드 + 번들 생성
./make-app.sh --no-build      # 이미 만든 target/release/foldersize 로 번들만 생성
open dist/FolderSize.app
```

`dist/FolderSize.app` 를 `/Applications` 로 끌어다 놓으면 설치됩니다. 번들은 ad-hoc 서명이라
다른 Mac 으로 내려받은 사본은 첫 실행 때 *시스템 설정 → 개인정보 보호 및 보안 → 그래도 열기*
가 필요합니다. 번들 실행 시 `config.json` 은
`~/Library/Application Support/FolderSize/` 에 저장되고, 단독 바이너리는 예전처럼 바이너리
옆에 저장됩니다.

앱 아이콘은 번들의 `assets/FolderSize.icns` 가 담당합니다. 단독 바이너리에는 아이콘 리소스가
없어 Dock 에 일반 실행 파일 아이콘이 뜨는데, 이때는 앱이 `assets/icon-256.png` 를 창 아이콘으로
`eframe` 에 넘겨 시작 시 `NSApp` 에 적용되므로 `cargo run` 으로 실행해도 번들과 같은 아이콘이
보입니다. `make-app.sh` 는 번들을 LaunchServices 에 다시 등록하므로 다시 빌드해도 Dock 이 예전
기록에 머무르지 않습니다.

Dock 에 예전 아이콘이 계속 보이면 앱을 종료하고 Dock 항목을 지운 뒤 `dist/FolderSize.app` 를
다시 끌어다 놓으세요(`killall Dock` 로 Dock 을 재시작해도 됩니다).

경로를 지정하지 않으면 홈 폴더에서 시작합니다. 실행 중에도 툴바의 **Choose folder…** 로
폴더를 바꿀 수 있습니다.

### 운영체제별 참고 사항

| 운영체제 | 참고 사항 |
| --- | --- |
| **Windows** | MSVC 툴체인 사용(`rustup default stable-x86_64-pc-windows-msvc`). 추가 패키지 없음. |
| **macOS** | Xcode 커맨드 라인 도구 설치(`xcode-select --install`). |
| **Linux** | winit/glow 에 필요한 개발 패키지가 필요합니다.<br>`sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev libgl1-mesa-dev`<br>Wayland 와 X11 모두 지원합니다. 폴더 선택 대화상자는 XDG 데스크톱 포털을 사용합니다(GTK 불필요). |

## 단축키

| 키 | 동작 |
| --- | --- |
| `F5` | 현재 기준 폴더 다시 스캔(인덱스도 갱신) |
| `Ctrl+1` | Chart 탭 |
| `Ctrl+2` | Files 탭 |
| `Ctrl+D` | 라이트 / 다크 테마 전환 |
| `Esc` | 종류별 파일 목록 닫기 |

## 동작 방식

| 파일 | 역할 |
| --- | --- |
| `src/scan.rs` | 디렉터리 순회, 용량/파일 종류 합계, 종류별 파일 검색, 용량 문자열 포맷. |
| `src/index.rs` | 스캔 인덱스: 폴더마다 파일 하나, 현재 디렉터리와 비교해 유효성 검사. |
| `src/actions.rs` | 우클릭 메뉴 동작: 편집기로 열기, 이름 변경, 휴지통, 속성 창, ZIP, 복사. |
| `src/app.rs` | 애플리케이션 상태, 백그라운드 스캔 메시지, 대화상자, 드래그 앤 드롭, 전체 UI. |
| `src/ui.rs` | 용량 막대, 아이콘, 화살표, 말줄임 텍스트, 도넛 차트 그리기. |
| `src/drives.rs` | 마운트된 볼륨과 여유 공간(`sysinfo` 사용). |
| `src/theme.rs` | 색상 팔레트, egui 스타일, 시스템 CJK 폰트 로딩. |
| `assets/make-icon.py` | 앱 아이콘을 그리고 macOS 번들용 `assets/FolderSize.icns` 를 만듭니다. |

스캔은 백그라운드 스레드에서 수행하고 `mpsc` 채널로 UI 에 전달하므로, 용량이 큰 폴더에서도
창이 멈추지 않습니다. 목록은 두 단계로 전달됩니다. 먼저 구조(이름과 종류)를 보여주고,
각 항목의 재귀 용량이 계산되는 즉시 값을 채웁니다. 스캔이 끝난 폴더는 인덱스에 기록되고,
다음 방문 때는 `read_dir` 한 번으로 캐시된 이름과 비교해 일치하면 재귀 탐색을 생략합니다.
압축·복사·삭제 같은 오래 걸리는 작업은 별도 스레드에서 실행되고 결과는 우하단 알림으로
표시됩니다.

파일 종류는 확장자로 구분합니다:

| 종류 | 예 |
| --- | --- |
| 문서 | `pdf` `doc(x)` `xls(x)` `ppt(x)` `txt` `md` `csv` `hwp` `hwpx` |
| 이미지 | `png` `jpg` `gif` `webp` `svg` `heic` `psd` `raw` |
| 동영상 | `mp4` `mkv` `avi` `mov` `webm` |
| 오디오 | `mp3` `wav` `flac` `aac` `m4a` |
| 코드 | `rs` `c` `cpp` `cs` `py` `js` `ts` `go` `java` `html` `css` `json` `toml` |
| 압축 | `zip` `rar` `7z` `tar` `gz` `iso` `dmg` |
| 시스템 | `exe` `dll` `sys` `so` `dylib` `bin` `log` `tmp` `cache` |
| 기타 | 그 외 모든 확장자 |

## 테스트

```bash
cargo test
cargo clippy --release
```

![다크 테마](docs/screenshot-dark.png)

## 라이선스

MIT
