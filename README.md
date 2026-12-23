# Rust Music

Apple Music / Spotify 스타일의 모던한 경량 음악 플레이어입니다. 로컬 음악 라이브러리를 태그 기반으로 검색·재생하고, 실시간 가사와 온디바이스 추천을 지원합니다.

- 실행 파일: `rustmusic.exe` (Windows, 단일 파일) / `Rust Music.app` (macOS) / Android (`mobile/android`) / iOS (`mobile/ios`)
- 플랫폼: Windows 10/11 (64비트), macOS 11+ (Apple Silicon / Intel), Android 8.0+ (API 26+), iOS 15+
- UI 언어: 한국어, English, 日本語, 简体中文, Español, Deutsch, Français

## 주요 기능

### 음악 재생
- 지원 형식: MP3, FLAC, WAV, OGG, Opus, M4A, AAC, AIFF, MP4
- 재생/일시정지, 탐색(seek), 볼륨/음소거, 셔플, 반복(끄기/전체/한 곡)
- 이전/다음 곡 이동 및 재생 기록 기반 탐색
- 향상된 탐색 안정성을 위한 gapless 재생 지원

### 라이브러리 관리
- 폴더 단위 추가·제거, 수동 재스캔, 파일 직접 열기
- 전체 곡 / 앨범 / 아티스트 / 좋아요 / 가사 있음 / 재생목록 / 폴더 보기
- 앨범 아트, 태그, 비트레이트 등 메타데이터 표시 및 편집
- 태그 편집 시 파일명을 `아티스트 - 곡명` 형식으로 일괄 변경 가능 (가사 사이드카 포함)
- 좋아요한 곡을 WMP 호환 `Favorites.wpl`로 자동 동기화

### 강력한 메타데이터 검색
여러 키워드를 공백으로 구분해 AND 조건으로 검색합니다. `필드:값` 형식과 한국어 필드명을 지원합니다.

| 필드 | 별칭 | 예시 |
|------|------|------|
| `title` | `제목` | `title:라일락` |
| `artist` | `아티스트`, `가수` | `artist:아이유` |
| `album` | `앨범` | `album:LILAC` |
| `albumartist` | | `albumartist:IU` |
| `genre` | `장르` | `genre:K-Pop` |
| `year` | `연도` | `year:2021` |
| `composer` | `작곡` | `composer:이민수` |
| `comment` | `코멘트` | `comment:ost` |
| `lyrics` | `lyric`, `sub`, `자막`, `가사` | `lyrics:사랑` |
| `format` | `ext`, `형식` | `format:flac` |
| `path` | `경로`, `file` | `path:IU` |
| `bitrate` | | `bitrate:320` |
| `tag` | `meta` | `tag:replaygain` |

예: `artist:아이유 year:2021 format:flac`

### 실시간 가사 / 자막
- 동기화 가사(`.lrc`) 및 일반 가사(`.srt`, `.vtt`, `.txt`) 표시
- 오디오 파일 내장 가사(ID3 USLT/SYLT 등) 및 앨범 폴더 사이드카 자동 로드
- [LRCLIB](https://lrclib.net) 온라인 동기화 가사 검색 (인터넷 연결 시)
- 가사 텍스트 편집기 및 재생에 맞춰 직접 싱크를 찍는 탭 싱크 모드
- 편집한 가사를 `.lrc` / `.txt` 사이드카로 저장 또는 오디오 파일에 내장
- 가사 집중(미니) 모드, 항상 위 핀 고정, 가사 패널 토글

### 재생목록
- 재생목록 생성·삭제·곡 추가/제거
- WPL / ZPL / M3U8 / M3U 가져오기
- WMP 호환 위치(Windows: `%USERPROFILE%\Music\Playlists`, macOS: `~/Music/Playlists`)에 저장

### 홈 화면 및 추천
- 온디바이스 오디오 분석(BPM, 분위기 등)과 청취 기록을 기반으로 한 맞춤 추천
- 최근 재생 및 좋아요 기반 취향 프로필

### UI
- Apple Music / Spotify 스타일의 모던 UI, 둥근 모서리와 커스텀 타이틀바
- 창 폭에 따라 자동 전환되는 반응형 레이아웃
  - **데스크톱 (`>= 960px`)**: 사이드바 + 메인 + 가사/대기열 3단 분할 및 하단 풀 플레이어 바
  - **컴팩트/태블릿 (`640px ~ 959px`)**: 슬라이드 오버 내비게이션 드로어 + 적응형 플레이어 바
  - **모바일 (`< 640px`)**: 상단 검색 헤더, 2줄 터치 친화적 곡 리스트, 하단 미니 플레이어 + 5탭 내비게이션 바, 단일 열 확장 플레이어(플레이어/가사 전환)
- 라이트/다크 테마 전환
- 7개 언어 UI

## 설치 및 실행

1. [Releases](../../releases)에서 최신 `rustmusic.exe`를 다운로드합니다.
2. 원하는 폴더에 두고 실행합니다.

설치 프로그램이나 레지스트리 등록은 없으며, 실행 파일 하나로 동작합니다. 첫 실행 시 음악 폴더를 추가하면 라이브러리를 스캔합니다.

### 단축키

| 키 | 동작 |
|----|------|
| `Space` | 재생 / 일시정지 |
| `←` / `→` | 5초 뒤로 / 앞으로 탐색 |
| `↑` / `↓` | 볼륨 5% 조절 |
| `Ctrl+F` / `Cmd+F` | 검색창 포커스 |
| `Esc` | 모달/편집기 닫기 |
| `Enter` | 탭 싱크 모드에서 현재 시점 스탬프 |

## 데이터 저장 위치

사용자 설정과 캐시는 아래 경로에 저장됩니다.
- Windows: `%APPDATA%\RustMusic\`
- macOS: `~/Library/Application Support/RustMusic/`
- Linux/기타 Unix: `$XDG_DATA_HOME/RustMusic/` (또는 `~/.local/share/RustMusic/`)

| 파일 | 내용 |
|------|------|
| `config.json` | 테마, 언어, 음악 폴더, 좋아요, 재생 설정 |
| `library_cache.json` | 음악 라이브러리 스캔 캐시 |
| `analysis_cache.json` | 오디오 분석 결과 (BPM, 분위기) |
| `listening_history.json` | 청취 기록 |
| `startup.log` | 최근 실행 로그 (문제 진단용, 매 실행 덮어씀) |
| `Playlists\` | 기본 음악 폴더(`Music/Playlists`)를 찾을 수 없을 때의 재생목록 저장 위치 |

- 백업/이전: 위 폴더를 복사하면 설정과 청취 기록이 그대로 유지됩니다.
- 초기화: 위 데이터 폴더를 삭제하면 앱이 초기 상태로 시작합니다. (원본 음악 파일은 변경되지 않습니다.)
- 이전 이름(`NTMusicPlayer`)으로 저장된 설정과 캐시는 첫 실행 시 자동으로 마이그레이션됩니다.
- 온라인 가사 캐시는 데이터 폴더 아래 `lrc_cache\`에 저장됩니다.

## 빌드 방법

### Windows

[Rust 툴체인](https://rustup.rs)이 설치된 Windows 환경에서:

```powershell
cargo build --release
```

- 결과물: `target\release\rustmusic.exe`
- 릴리즈 프로필은 `opt-level = 3`, LTO, 심볼 스트립이 적용됩니다.
- `build.rs`가 `assets/icon.ico`를 실행 파일 리소스에 자동 포함합니다.
- 실행에 필요한 폰트와 아이콘은 바이너리에 포함되므로 별도 파일 배포가 필요 없습니다.

### macOS

[Rust 툴체인](https://rustup.rs)이 설치된 macOS 환경에서:

```bash
# 직접 실행
cargo run --release

# .app 번들 생성 (target/release/Rust Music.app)
./scripts/bundle-macos.sh
```

- 번들에는 `assets/icon.icns`와 `Info.plist`가 자동 포함됩니다.
- 설치하려면 생성된 `target/release/Rust Music.app`을 `/Applications`로 복사하세요.
- macOS에서는 네이티브 신호등 창 버튼(닫기/최소화/확대)과 Finder 표시(`open -R`), `Cmd+F` 검색 단축키를 지원합니다.

### Android

Rust Android 타겟(`aarch64-linux-android`, 에뮬레이터용 `x86_64-linux-android`)과 Android NDK가 설치된 환경에서:

```bash
# Rust 공유 라이브러리(librustmusic.so) 빌드 및 jniLibs 복사
./scripts/build-android.sh arm64   # 실기기 (arm64-v8a)
./scripts/build-android.sh all     # 실기기 + 에뮬레이터 (arm64-v8a, x86_64)
```

그다음 Android Studio에서 `mobile/android` 프로젝트를 열어 실행하거나 APK를 빌드합니다.

### iOS (iPhone / iPad)

Xcode와 Rust iOS 타겟(`aarch64-apple-ios-sim`, `aarch64-apple-ios`)이 설치된 macOS 환경에서:

```bash
# 정적 라이브러리(librustmusic.a) 수동 빌드 (Xcode 빌드 시에도 자동 실행됨)
./scripts/build-ios.sh sim debug     # iOS 시뮬레이터
./scripts/build-ios.sh device release # 실기기 (iPhone/iPad)

# Xcode 프로젝트 열기
open mobile/ios/RustMusic.xcodeproj
```

- iOS 파일 앱(`나의 iPhone > Rust Music`)에서 음악 파일을 바로 추가할 수 있도록 `UIFileSharingEnabled`가 활성화되어 있습니다.
- 백그라운드 오디오 재생(`UIBackgroundModes: audio`)을 지원합니다.

### 테스트

```bash
cargo test
```

## 배포 시 참고

- `rustmusic.exe`만 배포하면 됩니다. 추가 DLL이나 리소스 파일은 필요하지 않습니다.
- 인터넷이 없는 환경에서도 로컬 재생, 검색, 가사 편집은 모두 동작하며, LRCLIB 온라인 가사 검색만 비활성화됩니다.
- EXE에 버전 정보와 아이콘이 포함되어 있습니다. 릴리즈 노트에는 지원 형식과 데이터 저장 위치 변경 여부를 함께 안내하는 것을 권장합니다.
- 사용자 데이터(`%APPDATA%\RustMusic`)는 앱 삭제 시 자동으로 제거되지 않으므로 필요 시 수동 삭제를 안내합니다.
- Windows SmartScreen 경고가 표시될 수 있으며, 코드 서명 인증서가 있으면 서명 후 배포하는 것이 좋습니다.

## 기술 스택

Rust · [egui/eframe](https://github.com/emilk/egui) · [rodio](https://github.com/RustAudio/rodio) / [symphonia](https://github.com/pdeljanov/Symphonia) · [lofty](https://github.com/Serial-ATA/lofty-rs) · [ureq](https://github.com/algesten/ureq)

임베드 폰트: Pretendard (SIL Open Font License)
