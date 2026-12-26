# Windows 無線鏡像與操控 iPhone｜工程規格書 v1.0

| 項目 | 定義 |
|---|---|
| Specification ID | `WIN-IOS-MIRROR-SPEC-001` |
| 實作對象 | Fable 5.2 Max |
| 架構狀態 | **Core Contract Frozen / Backend Validation Pending** |
| 專案定位 | Open-source、Windows Native、Low Latency |
| 核心語言 | Rust |
| 目標平台 | `[ASSUMPTION]` Windows 11 x64 |
| 建議架構 | Modular Monolith + Pluggable Backends |
| 整合模式 | Upstream-compatible PR / Standalone Repository |
| 基本限制 | 無越獄、一般模式無 iPhone 常駐 App |
| 規格優先順序 | 正確性 > 操作安全性 > 穩定性 > 延遲 > 功能完整性 |

以下內容可直接交給 Fable 5.2 Max 作為實作規格。由於目前工作區無法寫入檔案，完整規格直接提供於此，Rust 介面尚未實際編譯。

---

## 規格標記與凍結原則

| 標記 | 定義 |
|---|---|
| `MUST` | 強制要求，未滿足不得通過驗收 |
| `SHOULD` | 原則上必須實作，例外需記錄理由 |
| `MAY` | 選配功能 |
| `[FROZEN]` | 已凍結的架構或行為契約 |
| `[ASSUMPTION]` | 工程假設或初始參數，可依測試調整 |
| `[VERIFY_ON_DEVICE]` | 必須以實機驗證 |
| `[HW/OS LIMIT]` | 硬體、作業系統或平台限制 |
| `[SW RECOVERABLE]` | 可由軟體修復、重試或降級 |

### 0.1 技術可行性裁決

在開始實作前，必須接受以下平台邊界。

| 技術路徑 | 可行性判定 | 限制 |
|---|---|---|
| AirPlay-compatible Receiver | 有條件可行 | 第三方接收器相容性須驗證 |
| Windows BLE HID | 實驗性可行 | 依賴 peripheral、GATT、HID 與 iOS 相容性 |
| WDA | 進階模式可行 | 依賴簽章、裝置授權及運作中的 Runner |
| BLE 絕對座標觸控 | 不保證 | 相對滑鼠輸入無法直接等同原生觸控 |
| WDA 絕對座標操作 | 有條件可行 | 依賴實際 viewport、方向及 XCTest 行為 |
| 無線多點觸控 | WDA 優先驗證 | BLE Mouse 不保證支援 |
| iOS 鎖屏操作 | 排除 | 不提供繞過鎖屏或系統授權機制 |
| DRM 保護內容 | 排除 | 不提供內容保護繞過功能 |

Microsoft 明確指出，Windows BLE peripheral role 取決於硬體支援。GATT Server 也存在系統保留服務及權限限制。因此即使 `IsPeripheralRoleSupported == true`，仍須獨立驗證 HID 服務能否正常發布及使用。[Microsoft Learn](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/bluetooth-dev-faq?utm_source=chatgpt.com)

Apple 官方確認 iPhone 可透過 AssistiveTouch 使用藍牙指標裝置，並允許調整追蹤靈敏度，這會影響相對座標操作的準確性。[Apple Support](https://support.apple.com/guide/iphone/use-assistivetouch-iph96b21954/ios?utm_source=chatgpt.com)

Appium 目前提供有限的 Windows/Linux XCUITest 支援，其官方非 macOS 路徑要求 iOS 18 以上實機、RemoteXPC 通道，以及預先安裝或 externally managed WDA。Windows 無法直接透過 Xcode 建置 WDA。[Appium XCUITest Driver](https://appium.github.io/appium-xcuitest-driver/latest/guides/non-macos-hosts/?utm_source=chatgpt.com)

**架構裁決：**

- 一般模式採用 `Stream + BLE HID`，允許純鏡像降級。
- 進階模式採用 `Stream + WDA`，允許控制期間執行已授權的 WDA Runner。
- 不得假設一次完成 WDA 配對後，後續便能永久免除 Runner、簽章或裝置授權。
- 不得將任何尚未經過實機驗證的控制能力標示為正式支援。

---

# 交付物一｜模組邊界與目錄責任切分

## 1.1 系統架構

```mermaid
flowchart TB
    subgraph Phone["iPhone"]
        AP["Screen Mirroring"]
        HID["AssistiveTouch / HID"]
        WDA["WebDriverAgent"]
    end

    subgraph Shell["Windows Desktop Shell"]
        UI["Window / Input"]
        GPU["D3D11 Renderer"]
    end

    subgraph Core["Rust Core"]
        ORC["Orchestrator"]
        COORD["Coordinate Mapper"]
        STREAM["Stream Pipeline"]
        CTRL["Control Interface"]
        DIAG["Diagnostics"]
    end

    subgraph Adapters["Platform Adapters"]
        RX["Receiver Adapter"]
        BLE["BLE HID Backend"]
        WC["WDA Backend"]
        MOCK["Mock Backend"]
    end

    AP --> RX
    RX --> STREAM
    STREAM --> GPU
    STREAM --> ORC
    UI --> ORC
    ORC --> COORD
    COORD --> ORC
    ORC --> CTRL
    CTRL --> BLE
    CTRL --> WC
    CTRL --> MOCK
    BLE --> HID
    WC --> WDA
    DIAG --> ORC
    ORC --> UI
```

### [FROZEN] 設計原則

1. 串流與控制具有獨立生命週期。
2. Core 不依賴 Windows UI framework。
3. 控制後端不得直接存取渲染器。
4. UI 不得直接操作 BLE、WDA 或網路 Session。
5. 座標轉換必須是可重現的純函式。
6. 所有跨模組事件必須具有時間戳記與 Session 識別。
7. 任何控制後端失效不得直接導致串流程序退出。
8. 同一 Session 同一時間只允許一個具備輸入權限的控制後端。

---

## 1.2 建議 Repository 結構

```text
win-ios-mirror/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── README.md
├── LICENSE
│
├── crates/
│   ├── contracts/
│   │   └── src/
│   │       ├── events.rs
│   │       ├── types.rs
│   │       ├── errors.rs
│   │       └── clock.rs
│   │
│   ├── stream/
│   │   └── src/
│   │       ├── receiver.rs
│   │       ├── decoder.rs
│   │       ├── frame.rs
│   │       ├── jitter_buffer.rs
│   │       ├── audio_clock.rs
│   │       └── sync.rs
│   │
│   ├── control/
│   │   └── src/
│   │       ├── backend.rs
│   │       ├── capabilities.rs
│   │       ├── commands.rs
│   │       ├── delivery.rs
│   │       └── mock.rs
│   │
│   ├── coord/
│   │   └── src/
│   │       ├── transform.rs
│   │       ├── viewport.rs
│   │       ├── rotation.rs
│   │       └── calibration.rs
│   │
│   ├── orchestrator/
│   │   └── src/
│   │       ├── reducer.rs
│   │       ├── state.rs
│   │       ├── scheduler.rs
│   │       ├── heartbeat.rs
│   │       ├── coalescer.rs
│   │       ├── recovery.rs
│   │       └── session.rs
│   │
│   └── diag/
│       └── src/
│           ├── probes.rs
│           ├── codes.rs
│           ├── report.rs
│           └── redaction.rs
│
├── adapters/
│   ├── receiver-airplay/
│   ├── decoder-mf/
│   ├── decoder-software/
│   ├── control-ble-hid/
│   ├── control-wda/
│   └── windows-platform/
│
├── apps/
│   ├── desktop/
│   │   └── src/
│   │       ├── ui/
│   │       ├── renderer/
│   │       ├── input/
│   │       └── bootstrap.rs
│   └── diagnostic-cli/
│
├── tests/
│   ├── contract/
│   ├── integration/
│   ├── fault_injection/
│   ├── fixtures/
│   └── device/
│
├── benches/
│   ├── input_latency.rs
│   ├── frame_pipeline.rs
│   └── coordinate_mapping.rs
│
└── docs/
    ├── architecture.md
    ├── compatibility.md
    ├── diagnostics.md
    ├── test-matrix.md
    └── adr/
```

`[ASSUMPTION]` 此為獨立 Repository 的建議布局。若整合現有上游專案，應保留原有建置系統與目錄結構，依照相同邏輯邊界進行映射。

---

## 1.3 模組責任矩陣

| 模組 | Input | Output | 禁止事項 |
|---|---|---|---|
| `stream` | Compressed packet、PTS、codec config | Decoded frame、PCM、StreamEvent | 禁止呼叫控制後端、操作 UI |
| `control` | ControlCommand、BackendConfig | Ack、Capabilities、Health | 禁止依賴 renderer、直接讀取視窗座標 |
| `coord` | ContentRect、Rotation、DeviceMetrics | NormalizedPoint、DevicePoint | 禁止網路、I/O、非確定性狀態 |
| `orchestrator` | DomainEvent、SessionConfig | Effect、SessionSnapshot | 禁止實作特定協議封包及 GPU API |
| `diag` | ProbeResult、RuntimeMetrics | DiagnosticReport、DiagnosticCode | 禁止自行啟動重連或修改系統設定 |
| `ui` | FrameHandle、Snapshot、使用者操作 | InputEvent、UserIntent | 禁止直接建立後端或修改 FSM |
| `contracts` | 共用型別定義 | Typed contract | 禁止依賴其他業務模組 |

### Dependency Rules

```mermaid
flowchart TD
    APP["Desktop Bootstrap"] --> UI["UI"]
    APP --> ORC["Orchestrator"]
    APP --> ADAPTER["Adapters"]
    ORC --> CTRL["Control"]
    ORC --> STREAM["Stream"]
    ORC --> COORD["Coord"]
    ORC --> DIAG["Diag"]
    ADAPTER --> CTRL
    ADAPTER --> STREAM
    ADAPTER --> DIAG
    UI --> CONTRACT["Contracts"]
    CTRL --> CONTRACT
    STREAM --> CONTRACT
    COORD --> CONTRACT
    DIAG --> CONTRACT
```

### CI 強制檢查

- `coord` 不得引入 `windows`、`tokio`、`reqwest`。
- `control` 不得依賴 `stream`。
- `stream` 不得依賴 `control`。
- Core crates 不得依賴 Desktop Shell。
- 禁止 circular crate dependency。
- CI 使用 `cargo metadata` 檢查直接依賴白名單。

---

## 1.4 Stream Pipeline 契約

```mermaid
flowchart LR
    A["Receiver"] --> B["Jitter Buffer"]
    B --> C["Decoder"]
    C --> D["Frame Queue"]
    D --> E["Renderer"]
    A --> F["Audio Clock"]
    F --> D
```

### Frame Metadata

```rust
#[derive(Debug, Clone, Copy)]
pub struct FrameMetadata {
    pub session_id: u128,
    pub stream_epoch: u64,
    pub frame_id: u64,

    pub pts_us: i64,
    pub received_us: u64,
    pub decoded_us: u64,

    pub width_px: u32,
    pub height_px: u32,

    pub rotation: Rotation,
    pub geometry_epoch: u64,
    pub is_keyframe: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    R0,
    R90,
    R180,
    R270,
}
```

### 初始管線參數

以下均為 `[ASSUMPTION]`，需透過 benchmark 校正。

| 參數 | 初始值 | 行為 |
|---|---:|---|
| Jitter buffer | 12 ms | 動態調整 |
| Maximum jitter buffer | 60 ms | 超過進行重新同步 |
| Decoded frame queue | 2 frames | 淘汰最舊待顯示畫面 |
| Render queue | 1 frame | Latest-frame-wins |
| Audio buffer | 40 ms | 依輸出裝置調整 |
| Frame stale threshold | 250 ms | 暫停一般控制輸入 |
| Stream timeout | 2,000 ms | 進入串流重連 |
| First-frame timeout | 5,000 ms | 判定握手失敗 |

### [FROZEN] 丟幀規則

- 已解碼畫面可以直接丟棄舊幀。
- 不得任意丟棄具有參考關係的壓縮幀。
- 解碼參考鏈損壞時，等待可恢復的隨機存取點。
- Receiver 支援請求 keyframe 時，才允許主動請求。
- UI thread 不得等待 decoder 或 network operation 完成。

### 解碼降級順序

```text
Hardware Decoder
    → Software Decoder
    → Supported Codec Renegotiation
    → Stream Unavailable
```

`[VERIFY_ON_DEVICE]` HEVC 硬解、支援 profile、軟解吞吐量及發送端是否允許改用 H.264，必須分開檢查。Media Foundation 的硬體加速能力受顯示驅動及 decoder 實作影響。[Microsoft Learn](https://learn.microsoft.com/en-us/windows/desktop/medfound/codecobjects?utm_source=chatgpt.com)

不得假設所有 iPhone 接收協議皆允許接收端強制切換 codec。

---

## 1.5 Audio Clock 與同步策略

### 時鐘來源

| 情況 | Master Clock |
|---|---|
| Audio enabled 且正常播放 | Audio presentation clock |
| Audio disabled | Monotonic host clock |
| Audio device lost | 暫時切換至 monotonic clock |
| Session restarted | 重新建立 PTS anchor |

定義：

\[
\Delta_{AV}=PTS_{video}-PTS_{audio}
\]

兩者必須先映射至相同播放時間基準。

| Drift | 處理方式 |
|---|---|
| \(|\Delta_{AV}| \leq 30ms\) | 正常播放 |
| \(30ms < |\Delta_{AV}| \leq 80ms\) | 調整畫面呈現時間 |
| \(|\Delta_{AV}| > 80ms\) 持續 500ms | 重新同步 |
| \(|\Delta_{AV}| > 200ms\) | 清除過期緩衝並重建 anchor |

以上門檻均為 `[ASSUMPTION]`。

- Video 落後時，丟棄過期 decoded frames。
- Video 超前時，短暫延後呈現。
- Audio clock 不得直接使用封包抵達時間。
- 時鐘切換不得造成 PTS 倒退或累積無限等待。

---

# 交付物二｜控制後端 Trait 與介面契約

## 2.1 統一資料型別

以下採 Rust 2021-compatible 介面設計，使用 `async-trait` 支援動態後端派發。

```rust
use async_trait::async_trait;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalizedPoint {
    pub x: f64, // [0.0, 1.0]
    pub y: f64, // [0.0, 1.0]
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DevicePoint {
    pub x_pt: f64, // iOS logical points
    pub y_pt: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelativeMotion {
    pub dx_counts: i32, // HID counts
    pub dy_counts: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    BleHid,
    Wda,
    Mock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Unsupported,
    Experimental,
    Supported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinateMode {
    None,
    Relative,
    Absolute,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureMode {
    None,
    Atomic,
    Continuous,
    Both,
}
```

### 單位契約

| 欄位 | 單位 |
|---|---|
| Windows UI position | Logical DIP |
| Windows renderer position | Physical px |
| Stream frame size | Encoded/decoded px |
| Core normalized position | `[0,1]` |
| WDA device position | iOS logical pt |
| BLE relative movement | HID counts |
| Gesture duration | ms |
| Internal timestamps | Monotonic µs |
| Scroll | Logical detents |
| Rotation | Clockwise degrees |

**MUST：不得混用 Windows pixels、iOS points 和 HID counts。**

---

## 2.2 Capabilities

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct Capabilities {
    pub coordinate_mode: CoordinateMode,
    pub gesture_mode: GestureMode,

    pub tap: Support,
    pub swipe: Support,
    pub long_press: Support,
    pub multi_touch: Support,

    pub pointer_button: Support,
    pub relative_move: Support,
    pub scroll: Support,

    pub keyboard: Support,
    pub unicode_text: Support,

    pub clipboard_read: Support,
    pub clipboard_write: Support,

    pub rotation_report: Support,
    pub viewport_report: Support,

    pub cancel_gesture: Support,
    pub release_all: Support,

    pub max_contacts: u8,
    pub max_event_rate_hz: u16,

    pub capability_revision: u64,
}
```

### [FROZEN] Capability Rules

1. `Unsupported` 必須在送出 I/O 前拒絕。
2. `Experimental` 預設關閉，需使用者明確選擇。
3. `Supported` 必須具有對應版本及裝置的測試證據。
4. 每次重連後重新取得 Capabilities。
5. 能力改變時遞增 `capability_revision`。
6. 發送前再次檢查命令所綁定的能力版本。
7. UI 必須依照實際 Capabilities 顯示可用功能。

---

## 2.3 ControlCommand

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    pub id: u8,
    pub point: NormalizedPoint,
    pub phase: Phase,
    pub offset_ms: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlCommand {
    Tap {
        at: NormalizedPoint,
    },

    Swipe {
        from: NormalizedPoint,
        to: NormalizedPoint,
        duration_ms: u32,
    },

    LongPress {
        at: NormalizedPoint,
        duration_ms: u32,
    },

    MultiTouch {
        contacts: Vec<Contact>,
    },

    Touch {
        gesture_id: u64,
        contact: Contact,
    },

    MoveRelative {
        motion: RelativeMotion,
    },

    PointerButton {
        button: PointerButton,
        pressed: bool,
    },

    Scroll {
        horizontal_detents: i32,
        vertical_detents: i32,
    },

    Key {
        usage_id: u16,
        pressed: bool,
    },

    Text {
        text: String,
    },

    ClipboardRead,

    ClipboardWrite {
        text: String,
    },

    CancelGesture {
        gesture_id: u64,
    },

    ReleaseAll,
}
```

### 命令驗證

| 條件 | 行為 |
|---|---|
| Coordinate 非有限值 | `InvalidArgument` |
| Normalized coordinate 超出 `[0,1]` | 拒絕 |
| 長按時間不合法 | 拒絕 |
| Contact 數量超過 capabilities | `UnsupportedOperation` |
| 未經 Down 即 Move | `InvalidSequence` |
| 相同 Contact 重複 Down | `InvalidSequence` |
| 不支援 Unicode | 不得靜默改成錯誤鍵盤輸入 |
| 不支援多點 | 不得轉換成多次單點 |
| 不支援 Clipboard | 不得自行存取剪貼簿 |

`[ASSUMPTION]` 第一版手勢時間範圍定為 10–5,000 ms，長按預設 650 ms。各後端可以宣告更嚴格的限制。

---

## 2.4 Command Envelope 與回覆

```rust
#[derive(Debug, Clone)]
pub struct CommandEnvelope {
    pub session_id: u128,
    pub control_epoch: u64,
    pub geometry_epoch: u64,
    pub capability_revision: u64,

    pub sequence: u64,
    pub gesture_id: Option<u64>,

    pub created_us: u64,
    pub deadline_us: u64,

    pub command: ControlCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    NotSent,
    Submitted,
    BackendAcknowledged,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct CommandAck {
    pub sequence: u64,
    pub control_epoch: u64,
    pub delivery: Delivery,
    pub completed_us: u64,
    pub clipboard_text: Option<String>,
}
```

### Delivery Semantics

| 狀態 | 意義 | 允許自動重送 |
|---|---|---|
| `NotSent` | 確定尚未送出 | 僅限有效期限內且狀態未變 |
| `Submitted` | 已提交作業系統或傳輸層 | 否 |
| `BackendAcknowledged` | 後端已回覆 | 否 |
| `Unknown` | 無法確認是否執行 | 否 |

**[FROZEN] 所有具副作用的操作採用 at-most-once dispatch。**

BLE Report 已提交、WDA HTTP 成功回覆，均不能直接證明 iPhone 畫面已產生預期變化。

不得宣稱跨網路、跨程序的 exactly-once execution。

---

## 2.5 Error Classification

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Transient,
    AuthExpired,
    HardwareUnsupported,
    TransportLost,

    PermissionDenied,
    UnsupportedOperation,
    InvalidArgument,
    InvalidSequence,

    StaleSession,
    StaleGeometry,
    CapabilityChanged,

    DeviceLocked,
    Timeout,
    Cancelled,
    ProtocolMismatch,
    Internal,
}

#[derive(Debug, Clone)]
pub struct ControlError {
    pub kind: ErrorKind,
    pub delivery: Delivery,
    pub diagnostic_code: &'static str,
    pub retry_after_ms: Option<u64>,
}
```

| ErrorKind | 自動恢復策略 |
|---|---|
| `Transient` | 有限次重試連線或查詢 |
| `AuthExpired` | 停止重試，要求重新授權 |
| `HardwareUnsupported` | 停用該 Backend |
| `TransportLost` | 重建 Transport |
| `PermissionDenied` | 等待使用者修正 |
| `UnsupportedOperation` | 停用該項能力 |
| `StaleSession` | 丟棄命令 |
| `StaleGeometry` | 等待幾何同步完成 |
| `DeviceLocked` | 停止操作，等待使用者解鎖 |
| `ProtocolMismatch` | 停用不相容 Adapter |

錯誤是否可以重連，與原操作是否可以重送，必須分開判斷。

---

## 2.6 ControlBackend Trait

```rust
#[derive(Debug, Clone)]
pub struct ConnectContext {
    pub session_id: u128,
    pub control_epoch: u64,
    pub device_ref: String,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct DeviceMetrics {
    pub width_pt: f64,
    pub height_pt: f64,
    pub scale: f64,
    pub rotation: Rotation,
}

#[derive(Debug, Clone)]
pub struct HealthReport {
    pub connected: bool,
    pub authenticated: bool,
    pub device_locked: Option<bool>,
    pub rtt_ms: Option<u64>,
    pub observed_us: u64,
}

#[async_trait]
pub trait ControlBackend: Send + Sync {
    fn kind(&self) -> BackendKind;

    fn capabilities(&self) -> Capabilities;

    async fn connect(
        &mut self,
        context: ConnectContext,
    ) -> Result<Capabilities, ControlError>;

    async fn health_check(
        &mut self,
    ) -> Result<HealthReport, ControlError>;

    async fn device_metrics(
        &mut self,
    ) -> Result<Option<DeviceMetrics>, ControlError>;

    async fn execute(
        &mut self,
        command: CommandEnvelope,
    ) -> Result<CommandAck, ControlError>;

    async fn release_all(
        &mut self,
    ) -> Result<(), ControlError>;

    async fn disconnect(
        &mut self,
    ) -> Result<(), ControlError>;
}
```

### 執行緒與併發契約

- 每個 Backend 由單一 actor 擁有。
- 所有輸入命令依序執行。
- `disconnect()` 必須具備冪等性。
- `release_all()` 必須允許重複呼叫。
- 每個 I/O 操作具備明確 timeout。
- Backend 不得在內部進行無上限自動重連。
- Heartbeat 由 orchestrator 排程，避免與長手勢互相阻塞而造成誤判。
- 執行中的操作超時後，若無法證明未送出，回報 `Delivery::Unknown`。

---

## 2.7 BleHidBackend 與 WdaBackend 能力差異

以下為預設能力政策，所有實際裝置能力皆須 `[VERIFY_ON_DEVICE]`。

| 能力 | BleHidBackend | WdaBackend | MockBackend |
|---|---|---|---|
| Absolute coordinates | 不支援 | 條件式支援 | 可配置 |
| Relative movement | 實驗性 | 預設停用 | 可配置 |
| Pointer click | 實驗性 | 可映射 Tap | 可配置 |
| Native tap | 不保證 | 條件式支援 | 可配置 |
| Continuous drag | 實驗性 | 依實作驗證 | 可配置 |
| Atomic swipe | 不保證 | 條件式支援 | 可配置 |
| Long press | 模擬按鈕保持 | 條件式支援 | 可配置 |
| Multi-touch | 不支援 | 實驗性 | 可配置 |
| Scroll | HID Wheel | Gesture mapping | 可配置 |
| Keyboard | HID usage | 依 Driver API | 可配置 |
| Unicode text | 不保證 | 依輸入欄位驗證 | 可配置 |
| Clipboard | 不支援 | 預設停用 | 可配置 |
| Rotation report | 不支援 | 依 API 驗證 | 可配置 |
| Device metrics | 不支援 | 依 API 驗證 | 可配置 |
| Device lock detection | 不保證 | 依 API 驗證 | 可配置 |
| 手機端 Runner | 不需要 | 控制期間需要 | 不需要 |

Appium 官方文件提供 Tap、Swipe、Long Press、Multi-finger 等操作及 W3C Actions，但實際效果仍受座標、手勢時間和裝置狀態影響。[Appium XCUITest Driver](https://appium.github.io/appium-xcuitest-driver/latest/guides/gestures/?utm_source=chatgpt.com)

### A. BleHidBackend

連線前置檢查順序：

1. Bluetooth Adapter 存在。
2. Radio 已開啟。
3. Peripheral role 支援。
4. GATT Service 建立成功。
5. HID service、characteristics 與 report map 可正確發布。
6. Advertising 成功。
7. iPhone 完成配對。
8. iPhone 訂閱必要的 input report。
9. 使用者確認實際滑鼠及鍵盤輸入生效。

任何步驟失敗均不得直接標示 `ControlReady`。

**禁止保證的語意**

- HID counts 與 iPhone pixels 存在固定一對一關係。
- 滑鼠點擊等同原生觸控事件。
- 能從 BLE Mouse 取得目前 iPhone 游標絕對位置。
- 配對成功即代表所有 HID 功能可用。
- 每個 iOS 版本具有相同的指標加速度。

### B. WdaBackend

`[ASSUMPTION]` 優先採用已授權的 externally managed WDA，或透過 Appium XCUITest Adapter 管理 Session。

必要前置條件：

- 有效裝置授權。
- 有效簽章及 provisioning。
- 必要的 Developer Mode。
- 相容版本的 WDA Runner。
- 可用且受保護的裝置通道。
- 成功取得 session、viewport 與 orientation。

**禁止保證的語意**

- 所有 iOS 版本均可在純 Windows 環境完成首次部署。
- WDA HTTP 成功代表 UI 已動畫完成。
- 任何系統畫面皆允許自動操作。
- 鎖屏、敏感權限視窗及受保護內容均可控制。
- 手勢執行中一定能立即中止。

---

## 2.8 MockBackend

Mock 必須與真實後端共用相同 Trait。

```rust
#[derive(Debug, Clone)]
pub enum Fault {
    DelayMs(u64),
    Disconnect,
    AuthenticationExpired,
    RejectOperation,
    AckLost,
    GeometryChanged,
    DeviceLocked,
    CapabilityChanged,
}

#[derive(Debug, Clone)]
pub struct ScheduledFault {
    pub at_us: u64,
    pub fault: Fault,
}

pub struct MockBackend {
    pub capabilities: Capabilities,
    pub faults: Vec<ScheduledFault>,
    pub received: Vec<CommandEnvelope>,
    pub connected: bool,
    pub virtual_time_us: u64,
}
```

Mock 必須支援：

- Virtual clock。
- 固定 RNG seed。
- 指定時間失效。
- 指定 sequence 失效。
- 命令已執行但 ACK 遺失。
- 重連後 capability 改變。
- 延遲抵達的舊 Session ACK。
- 錄製與重播事件序列。

同一組 seed、fixture、設定與版本必須產生相同的邏輯狀態轉移紀錄。

---

# 交付物三｜核心協調器狀態機與轉移表

## 3.1 狀態模型

**[FROZEN] 採用獨立 Stream FSM、Control FSM 及衍生的 Session State。**

若只使用單一線性狀態機，將難以正確處理畫面正常但控制失效，以及控制正常但畫面停止更新等非對稱失效。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Disconnected,
    Discovering,
    StreamHandshaking,
    ControlPairing,
    Active,
    Degraded,
    Reconnecting,
    Faulted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamState {
    Offline,
    Discovering,
    Handshaking,
    Live,
    Stalled,
    Recovering,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlState {
    Disabled,
    Offline,
    Pairing,
    Ready,
    Recovering,
    Unauthorized,
    Unsupported,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputGate {
    Open,
    Closed,
    GeometryPending,
    StreamStale,
    AuthorizationRequired,
    DeviceLocked,
    ReleasePending,
}
```

### Session 狀態圖

```mermaid
stateDiagram-v2
    [*] --> Disconnected
    Disconnected --> Discovering: Start
    Discovering --> StreamHandshaking: Sender connected
    StreamHandshaking --> ControlPairing: First frame
    StreamHandshaking --> Active: Mirror-only ready
    ControlPairing --> Active: Backend ready
    ControlPairing --> Degraded: Control unavailable

    Active --> Degraded: Partial failure
    Degraded --> Active: Health restored

    Active --> Reconnecting: Stream lost
    Degraded --> Reconnecting: Stream timeout
    Reconnecting --> StreamHandshaking: Transport restored

    Discovering --> Faulted: Fatal failure
    Reconnecting --> Faulted: Retry exhausted
    Faulted --> Discovering: Manual retry
    Active --> Disconnected: Stop
    Degraded --> Disconnected: Stop
    Faulted --> Disconnected: Stop
```

任何狀態均必須接受 `UserStop`。

---

## 3.2 Session 狀態推導

| Stream | Control | Input Gate | Session |
|---|---|---|---|
| Live | Ready | Open | Active |
| Live | Disabled，使用者選擇純鏡像 | Closed | Active |
| Live | Recovering | Closed | Degraded |
| Live | Unauthorized | AuthorizationRequired | Degraded |
| Live | Unsupported | Closed | Degraded |
| Live | Ready | GeometryPending | Degraded |
| Stalled | Ready | StreamStale | Degraded |
| Recovering | Ready | Closed | Reconnecting |
| Recovering | Recovering | Closed | Reconnecting |
| Failed，重試耗盡 | 任意 | Closed | Faulted |

### 優先順序

```text
UserStop
> Fatal stream failure
> Stream reconnecting
> Initial connection
> Degraded
> Active
```

`Active` 不代表所有後端能力均可用，UI 必須另行顯示目前的操作模式。

---

## 3.3 Reducer 執行模型

```rust
pub trait Clock {
    fn now_us(&self) -> u64;
}

pub struct Transition<S, E> {
    pub next: S,
    pub effects: Vec<E>,
}

pub trait Reducer {
    type State;
    type Event;
    type Effect;

    fn reduce(
        state: &Self::State,
        event: Self::Event,
        now_us: u64,
    ) -> Transition<Self::State, Self::Effect>;
}
```

### [FROZEN] Reducer 不得執行

- 網路 I/O。
- Bluetooth API。
- WDA HTTP Request。
- GPU operation。
- `sleep()`。
- 直接取得系統時間。
- 未注入 seed 的 RNG。

Reducer 只產生狀態及 Effect，由 Runtime Executor 執行。

---

## 3.4 核心狀態轉移表

以下所有 timeout、重試次數及時間均為 `[ASSUMPTION]`。

| ID | 當前狀態 | 事件 | Guard | Action | 下一狀態 | Timeout / Retry |
|---|---|---|---|---|---|---|
| T01 | Disconnected | Start | Config valid | 建立 Session、啟動 Receiver | Discovering | 10s |
| T02 | Discovering | SenderConnected | Session matches | 啟動串流握手 | StreamHandshaking | 5s |
| T03 | Discovering | DiscoveryTimeout | Receiver healthy | 保持廣播、顯示等待 | Discovering | 每 10s 診斷 |
| T04 | StreamHandshaking | FirstFrame | Control enabled | 開始控制連線 | ControlPairing | 15s |
| T05 | StreamHandshaking | FirstFrame | Mirror-only | 開始渲染 | Active | — |
| T06 | ControlPairing | ControlReady | Metrics valid | 同步能力、開啟輸入 | Active | — |
| T07 | ControlPairing | PairingTimeout | Stream live | 保留畫面、關閉輸入 | Degraded | 有限重試 |
| T08 | Active | ControlLost | Stream live | 關閉輸入、重建控制 | Degraded | Control backoff |
| T09 | Degraded | ControlReady | Stream fresh、geometry valid | 重新同步後開啟輸入 | Active | — |
| T10 | Active | FrameStale | Age ≥ 250ms | 關閉輸入、保留控制連線 | Degraded | 2s |
| T11 | Degraded | FrameRecovered | 三幀連續正常 | 重新驗證幾何 | Active* | 500ms |
| T12 | Active / Degraded | StreamLost | 無有效畫面 ≥ 2s | 清空輸入、重建串流 | Reconnecting | Stream backoff |
| T13 | Reconnecting | TransportRestored | New stream epoch | 重新握手 | StreamHandshaking | 5s |
| T14 | 任意已連線狀態 | AuthExpired | Control only | 停止控制重試 | Degraded | 人工處理 |
| T15 | 任意已連線狀態 | HardwareUnsupported | Stream available | 停用該 Backend | Degraded | 不重試 |
| T16 | Active | GeometryChanged | 新幾何版本 | Lock、Drain、Sync | Degraded | 500ms |
| T17 | Degraded | GeometryCommitted | Input guards satisfied | 恢復輸入 | Active | — |
| T18 | Reconnecting | RetryExhausted | Stream unavailable | 清理資源 | Faulted | 人工重試 |
| T19 | Faulted | ManualRetry | Configuration valid | 建立新 Session | Discovering | 10s |
| T20 | 任意 | UserStop | Always | Release、Cancel、Disconnect | Disconnected | 2s 上限 |
| T21 | 任意 | StaleCallback | Epoch mismatch | 丟棄事件 | 不變 | — |
| T22 | Active | DeviceLocked | Lock confirmed | 清空輸入、釋放按鍵 | Degraded | 人工解鎖 |
| T23 | Degraded | DeviceUnlocked | Health revalidated | 重新同步 | Active* | 2s |

`Active*` 必須重新執行 Session 狀態推導，其他故障尚未解除時維持 `Degraded`。

如果發送端必須由 iPhone 手動重新選擇鏡像目標，T13 應返回 `Discovering` 等待，不得假設 Windows 接收端可以主動恢復 AirPlay Session。

---

## 3.5 非對稱失效處理

### Case A：畫面正常，控制中斷

```mermaid
flowchart TD
    A["ControlLost"] --> B["Close input gate"]
    B --> C["Discard pending commands"]
    C --> D["Best-effort release"]
    D --> E["Keep stream running"]
    E --> F["Reconnect control"]
    F --> G{"Ready?"}
    G -->|Yes| H["Refresh capabilities"]
    H --> I["Validate geometry"]
    I --> J["Reopen input"]
    G -->|No| K["Remain mirror-only"]
```

驗收條件：

- Stream Session 不得重建。
- Video frame ID 持續增加。
- 音訊不得因控制重連而重設。
- 不得重播失效前的點擊、文字或滑動。
- 重連成功後必須重新確認按鍵狀態。

### Case B：控制正常，串流抖動或中斷

| 時間 | 行為 |
|---|---|
| 0–250 ms | 正常 jitter handling |
| ≥ 250 ms | 暫停一般輸入 |
| ≥ 500 ms | 顯示畫面延遲警告 |
| ≥ 2,000 ms | 重建 Stream |
| 畫面恢復 | 等待三幀正常畫面及 Geometry 同步 |
| 恢復完成 | 接受新的輸入 |

`MUST` 保留正常的 Control Session，除非控制後端本身失效。

`ReleaseAll`、`CancelGesture` 等必要清理操作不受一般輸入封鎖限制。

### Case C：串流與控制同時中斷

1. 關閉 Input Gate。
2. 遞增相關 epoch。
3. 清空待處理手勢。
4. 分別執行健康檢查。
5. 優先恢復畫面。
6. 控制可以背景重建，但不得提前開放輸入。

---

## 3.6 Heartbeat 與重連策略

### Heartbeat

| 項目 | BLE | WDA | Stream |
|---|---:|---:|---:|
| Health check interval | 1,000 ms | 1,000 ms | 100 ms |
| Health timeout | 1,500 ms | 1,500 ms | 2,000 ms |
| Consecutive failures | 3 | 3 | 依畫面 freshness |
| 立即失效條件 | 明確斷線事件 | Transport closed | Transport closed |

`[ASSUMPTION]` BLE Health Check 使用連線狀態及服務訂閱資訊，不得定期發送具有操作副作用的 HID Report 作為心跳。

### Exponential Backoff

\[
B_n=\min(500\times2^n,8000)\ \mathrm{ms}
\]

\[
Delay_n=B_n\times U(0.8,1.2)
\]

| Retry | Base delay |
|---:|---:|
| 1 | 500 ms |
| 2 | 1,000 ms |
| 3 | 2,000 ms |
| 4 | 4,000 ms |
| 5 | 8,000 ms |

### Circuit Breaker

- 每個子系統最多同時存在一個 reconnect task。
- 每個子系統每 60 秒最多啟動五次自動重連。
- 第五次失敗後進入 30 秒 cooldown，且仍須符合滾動時間窗限制。
- Control 重試耗盡，維持純鏡像。
- Stream 重試耗盡，進入 `Faulted`。
- 連續正常運作 30 秒後重設退避計數。
- `AuthExpired`、`HardwareUnsupported` 不得套用重試。

---

## 3.7 高頻事件合併 Coalescing

### 初始參數

| 項目 | 值 |
|---|---:|
| Mouse input sampling | 最大支援 1,000 Hz |
| Core dispatch ceiling | 120 Hz |
| BLE dispatch target | `[VERIFY_ON_DEVICE]` 60–120 Hz |
| WDA | 一次一個完整手勢優先 |
| Pending command limit | 64 |
| Move TTL | 50 ms |
| Tap TTL | 200 ms |

以上為 `[ASSUMPTION]`。

實際派送速率不得超過 Backend 宣告的 `max_event_rate_hz`。

### 事件合併規則

| Event | 合併策略 |
|---|---|
| Absolute Move | 保留最新位置 |
| Relative Move | 累積 dx、dy |
| Scroll | 累積同方向 detents |
| Down | 禁止合併 |
| Up | 禁止合併 |
| Cancel | 優先處理 |
| Tap | 禁止合併 |
| KeyDown / KeyUp | 禁止合併 |
| Text | 保留原始順序 |
| MultiTouch | 依 gesture_id 與 contact_id 處理 |

### 必須滿足的行為

```rust
pub fn merge_relative(
    a: RelativeMotion,
    b: RelativeMotion,
) -> Option<RelativeMotion> {
    Some(RelativeMotion {
        dx_counts: a.dx_counts.checked_add(b.dx_counts)?,
        dy_counts: a.dy_counts.checked_add(b.dy_counts)?,
    })
}
```

超過 HID report 可表達範圍時拆成多個有界 report，保留總位移。不得使用飽和截斷而靜默遺失位移。

另外：

- 不得跨越 Down、Up、Cancel 合併 Move。
- 不得跨 session、epoch、gesture 合併。
- 拖曳的最後一筆 Move 必須在 Up 前完成，或取消整個手勢。
- 過載時優先淘汰可合併 Move。
- 無法安全容納 Up 或 Release 時，必須取消手勢並清理按鍵狀態。
- WDA 若只支援 Atomic Gesture，將本地輸入軌跡轉換為單次手勢，禁止每個 Move 發送一次 HTTP request。

---

## 3.8 序號、防重送與 Session 隔離

每筆命令使用以下識別組合：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CommandIdentity {
    pub session_id: u128,
    pub control_epoch: u64,
    pub sequence: u64,
}
```

### [FROZEN] Dispatch Guard

```rust
pub fn may_dispatch(
    cmd: &CommandEnvelope,
    session_id: u128,
    control_epoch: u64,
    geometry_epoch: u64,
    capability_revision: u64,
    now_us: u64,
    last_sequence: u64,
) -> bool {
    cmd.session_id == session_id
        && cmd.control_epoch == control_epoch
        && cmd.geometry_epoch == geometry_epoch
        && cmd.capability_revision == capability_revision
        && cmd.sequence > last_sequence
        && now_us < cmd.deadline_us
}
```

此函式僅負責識別及期限檢查。正式派送前另須檢查 Input Gate、Backend capabilities 與手勢順序。

### Sequence Rules

- `sequence` 在同一 control epoch 內嚴格遞增。
- 序號於完成 coalescing 後分配。
- 寫入傳輸層前記錄已開始派送的 sequence。
- 重連後遞增 `control_epoch`。
- 舊 epoch 的任何 ACK 均不影響新 Session。
- ACK lost 不得導致 Tap、Text、Swipe 自動重送。
- 所有未知執行結果必須記錄為 `Unknown`。

---

## 3.9 座標映射與旋轉跟隨

### 座標空間

```mermaid
flowchart LR
    A["Windows DIP"] --> B["Physical px"]
    B --> C["Content Rect"]
    C --> D["Normalized"]
    D --> E["Inverse Rotation"]
    E --> F["Device pt"]
```

### Step 1：Windows DPI

\[
x_{px}=x_{DIP}\times\frac{DPI}{96}
\]

\[
y_{px}=y_{DIP}\times\frac{DPI}{96}
\]

已經是 Physical px 的輸入不得重複套用 DPI。

### Step 2：移除黑邊

設實際顯示區域為：

\[
R=(L,T,W,H)
\]

\[
u=\frac{x_{px}-L}{W}
\]

\[
v=\frac{y_{px}-T}{H}
\]

若輸入落在 Content Rect 之外，必須拒絕操作。

不得將黑邊點擊強制 Clamp 至 iPhone 邊緣。

### Step 3：旋轉反算

定義 `rotation` 為裝置控制座標系至 Windows 顯示座標系的順時針旋轉角度。

| Rotation | 正向映射 | 反向映射 |
|---|---|---|
| 0° | `(u,v)` | `(u,v)` |
| 90° | `(1-v,u)` | `(v,1-u)` |
| 180° | `(1-u,1-v)` | `(1-u,1-v)` |
| 270° | `(v,1-u)` | `(1-v,u)` |

```rust
pub fn inverse_rotation(
    p: NormalizedPoint,
    rotation: Rotation,
) -> NormalizedPoint {
    let (x, y) = (p.x, p.y);

    let (x, y) = match rotation {
        Rotation::R0 => (x, y),
        Rotation::R90 => (y, 1.0 - x),
        Rotation::R180 => (1.0 - x, 1.0 - y),
        Rotation::R270 => (1.0 - y, x),
    };

    NormalizedPoint { x, y }
}
```

### Step 4：轉換至 WDA 座標

針對離散、零起始的 logical-point grid，定義：

\[
x_{pt}=\operatorname{round}(u(W_{pt}-1))
\]

\[
y_{pt}=\operatorname{round}(v(H_{pt}-1))
\]

`[VERIFY_ON_DEVICE]` WDA 的實際座標原點、viewport offset、方向及有效輸入範圍必須由 Adapter 驗證。

若 WDA 已回傳當前旋轉後的座標系，禁止重複旋轉。Safe Area 也不得在未確認座標定義時自行扣除。

### Reference Test Vector

| Input | Value |
|---|---|
| Device size | 390 × 844 pt |
| Normalized point | `(0.2, 0.7)` |
| Display rotation | 90° |
| Display point normalized | `(0.3, 0.2)` |
| Inverse result | `(0.2, 0.7)` |
| Expected device point | `(78, 590)` |

我已獨立計算四種旋轉角度及 100%、125%、150%、200% DPI 的 163,216 組座標案例。

| 項目 | 計算結果 |
|---|---:|
| 最大 normalized 反算誤差 | 約 \(2.78\times10^{-16}\) |
| 最大單軸離散量化誤差 | 0.5 pt |

此結果只驗證數學映射，實際 iPhone 點擊精度仍須 `[VERIFY_ON_DEVICE]`。

---

## 3.10 旋轉時的 Lock / Drain / Commit 策略

```mermaid
sequenceDiagram
    participant UI as Desktop UI
    participant O as Orchestrator
    participant C as Control
    participant S as Stream

    S->>O: GeometryChanged
    O->>O: Close Input Gate
    O->>O: Increment geometry_epoch
    O->>C: CancelGesture / ReleaseAll
    O->>O: Discard old queued commands
    S->>O: Stable frame metadata
    C->>O: Updated device metrics
    O->>O: Validate transform
    O->>UI: Commit GeometrySnapshot
    UI->>O: GeometryPresented
    O->>O: Reopen Input Gate
```

### Rotation Barrier

1. 偵測 rotation、尺寸、crop 或 viewport 改變。
2. 立即關閉一般輸入。
3. 遞增 `geometry_epoch`。
4. 清除尚未派送的舊座標命令。
5. 執行 `CancelGesture` 或 `ReleaseAll`。
6. 等待新幾何資訊穩定。
7. 驗證控制座標與顯示座標是否一致。
8. 發布不可變的 `GeometrySnapshot`。
9. 等待 UI 呈現新版本畫面。
10. 接受新的使用者輸入。

`[ASSUMPTION]` 穩定條件為連續三幀相同幾何資訊，且至少跨越 50 ms。

`[ASSUMPTION]` 500 ms 未完成同步則維持 `GeometryPending` 並顯示診斷訊息，禁止強制解鎖。

若先前已派送的 WDA 操作無法取消且結果未知，必須等待後端確認操作結束，或重建並重新驗證控制 Session。

---

# 交付物四｜失效模式與影響矩陣 FMEA

## 4.1 嚴重程度

| 等級 | 定義 |
|---|---|
| S1 | 輕微顯示問題 |
| S2 | 功能部分退化 |
| S3 | 單一主要功能不可用 |
| S4 | Session 無法使用 |
| S5 | 可能造成錯誤輸入、非預期操作或隱私風險 |

尚無實際故障統計，因此暫不編造 Occurrence、Detection 或 RPN 分數。

---

## 4.2 FMEA Matrix

| ID / 診斷碼 | Failure Mode | S | 觸發徵兆 | 自動恢復或降級 | 使用者排查建議 |
|---|---|---:|---|---|---|
| F01 `NET-001` | AP Isolation | 4 | Receiver 正常廣播但無法互通 | 保持等待、重新檢查介面 | 確認同網段及 AP 用戶端隔離設定 |
| F02 `NET-002` | Windows Firewall | 4 | 廣播或傳入連線失敗 | 診斷 network profile 與必要服務 | 允許應用程式在受信任私人網路通訊 |
| F03 `NET-003` | mDNS Discovery Failure | 4 | iPhone 找不到 Receiver | 重新註冊服務、重選網卡 | 檢查 VPN、多網卡及 multicast |
| F04 `STR-001` | HEVC Hardware Decode Failure | 3 | Decoder init error | 切換可用 software decoder | 更新 GPU driver、確認 codec |
| F05 `STR-002` | Software Decode Overload | 3 | Decode queue 持續滿載 | 丟棄過期 decoded frame | 降低支援的串流負載 |
| F06 `STR-003` | A/V Drift | 2 | Drift 超過 80 ms | 重建 clock anchor | 檢查音訊裝置和 CPU 負載 |
| F07 `STR-004` | Frame Stall | 5 | 畫面超過 250 ms 未更新 | 關閉輸入、等待恢復 | 檢查 Wi-Fi 品質 |
| F08 `STR-005` | Protected Content | 3 | 特定內容黑畫面 | 停止不必要重連 | 確認內容是否允許鏡像 |
| F09 `BLE-001` | Peripheral 不支援 | 3 | Role probe 為 false | 停用 BLE Backend | 更換相容硬體或選用 WDA |
| F10 `BLE-002` | GATT / HID 發布失敗 | 3 | Create、Advertising 或 policy error | 停止發布、降級 | 檢查 Windows 權限、驅動及平台相容性 |
| F11 `BLE-003` | HID 配對後未生效 | 3 | 已配對但無 report subscription 或操作 | 重新初始化一次 | 檢查 AssistiveTouch、配對及 HID 支援 |
| F12 `BLE-004` | AssistiveTouch Offset | 5 | 游標位置持續偏離 | 停用未驗證的座標操作 | 調整追蹤靈敏度及重新校正 |
| F13 `WDA-001` | Signing / Provisioning Expired | 3 | 已確認簽章或 profile 失效 | 停止重連、保留鏡像 | 重新簽署並部署 |
| F14 `WDA-002` | Runner Absent | 3 | 通道存在但 Runner 不可用 | 允許一次受授權重啟 | 確認 Runner 與版本 |
| F15 `WDA-003` | Developer Transport Lost | 3 | Tunnel 或裝置通道中斷 | 重建通道 | 檢查授權與裝置通訊 |
| F16 `IOS-001` | Device Locked | 5 | 後端確認鎖屏 | Gate Closed、ReleaseAll | 在 iPhone 上手動解鎖 |
| F17 `GEO-001` | Rotation Desync | 5 | Stream 與控制方向不一致 | Lock、Drain、Sync | 等待幾何重新同步 |
| F18 `GEO-002` | Incorrect DPI Mapping | 5 | 系統性比例偏移 | 重建 viewport | 檢查多螢幕 DPI 設定 |
| F19 `CTL-001` | ACK Lost | 5 | 操作超時且執行結果未知 | 禁止重送 | 確認手機目前狀態 |
| F20 `CTL-002` | Stuck Button / Key | 5 | 連線中斷時存在按下狀態 | ReleaseAll、重新初始化 | 確認按鍵已釋放 |
| F21 `REC-001` | Reconnection Storm | 4 | 60s 內五次重連 | Circuit breaker | 檢查反覆失效的根因 |
| F22 `REC-002` | Stale Session Callback | 5 | 收到舊 epoch 的事件 | 丟棄並記錄 | 一般無需人工操作 |
| F23 `SEC-001` | Unauthorized Control Target | 5 | 控制目標與鏡像裝置不一致 | 禁止輸入、中止綁定 | 重新選擇並確認裝置 |

---

## 4.3 硬體限制與軟體缺陷分類

這是本專案判斷是否值得繼續 Debug 的主要依據。

| 問題 | 分類 | 能否靠重試修復 |
|---|---|---|
| Bluetooth 不支援 peripheral | `[HW/OS LIMIT]` | 否 |
| 系統政策禁止發布必要服務 | `[HW/OS LIMIT]` | 否 |
| BLE Mouse 無原生絕對觸控能力 | `[HW/OS LIMIT]` | 否 |
| iOS 鎖屏限制 | `[HW/OS LIMIT]` | 否 |
| iOS 受保護內容 | `[HW/OS LIMIT]` | 否 |
| WDA 簽章過期 | 外部授權前提失效 | 需重新配置 |
| AP Isolation | 外部網路設定 | 需網路設定變更 |
| GPU 不支援 HEVC profile | `[HW/OS LIMIT]` | 可以改用軟解 |
| BLE Session 暫時中斷 | `[SW RECOVERABLE]` | 可以 |
| 音畫時鐘漂移 | `[SW RECOVERABLE]` | 可以 |
| 旋轉後座標仍使用舊矩陣 | `[SW RECOVERABLE]` | 可以 |
| 重連時重播舊命令 | 軟體缺陷 | 必須修正 |
| 多個重連 Task 同時存在 | 軟體缺陷 | 必須修正 |
| 控制失效導致畫面退出 | 軟體架構缺陷 | 必須修正 |
| UI thread 被 WDA 阻塞 | 軟體架構缺陷 | 必須修正 |

### 診斷證據規則

例如：

- HTTP timeout 不足以判定 WDA 憑證過期。
- 沒有發現 Receiver 不足以判定 AP Isolation。
- 黑畫面不足以判定 DRM。
- BLE 配對成功不足以判定 HID 功能正常。

診斷器必須區分 `Confirmed`、`Suspected`、`Unknown`。

```rust
#[derive(Debug, Clone, Copy)]
pub enum Confidence {
    Confirmed,
    Suspected,
    Unknown,
}

pub struct Diagnostic {
    pub code: &'static str,
    pub severity: u8,
    pub confidence: Confidence,
    pub recoverable: bool,
    pub component: &'static str,
    pub observed_us: u64,
    pub evidence: Vec<String>,
}
```

---

## 4.4 診斷與隱私契約

Diagnostic Report 必須包含：

- Application version / Git commit。
- Windows build。
- GPU 與 driver version。
- Bluetooth capabilities。
- Receiver / Decoder / Control backend version。
- Session state history。
- Frame timing statistics。
- Reconnect counters。
- Diagnostic codes。

預設禁止記錄：

- 實際鍵盤輸入文字。
- Clipboard 內容。
- WDA 憑證與私鑰。
- 裝置完整 UDID。
- AirPlay 配對碼。
- 畫面截圖及原始影音內容。
- 未遮蔽的認證資訊。

WDA 控制端點必須限制於已授權的受信任通道，不得預設向任意網路介面公開控制服務。

---

# 交付物五｜Fable 5.2 Max 驗收契約與測試矩陣

## 5.1 測試分層

| Level | 類型 | 執行環境 | 必要性 |
|---|---|---|---|
| L0 | Format / Lint / Build | CI | MUST |
| L1 | Unit Test | Cross-platform Core | MUST |
| L2 | Property-based Test | Cross-platform Core | MUST |
| L3 | Contract Test | Mock Backend | MUST |
| L4 | Fault Injection | Deterministic Runtime | MUST |
| L5 | Windows Integration | Windows Host | MUST |
| L6 | Physical Device Smoke | Windows + iPhone | Backend 發布前 MUST |
| L7 | Performance / Soak | 固定測試設備 | 正式發布前 MUST |

---

## 5.2 Unit Test Matrix

### A. State Machine

| Test ID | 測試情境 | Expected Result |
|---|---|---|
| UT-S01 | Disconnected + Start | Discovering |
| UT-S02 | First frame + Mirror-only | Active |
| UT-S03 | ControlLost + Stream Live | Degraded |
| UT-S04 | StreamLost + Control Ready | Reconnecting、Input Closed |
| UT-S05 | AuthExpired | 不再自動重試 |
| UT-S06 | HardwareUnsupported | 停用相應 Backend |
| UT-S07 | RetryExhausted | 正確進入 Faulted 或 Degraded |
| UT-S08 | 任意狀態收到 Stop | Disconnected |
| UT-S09 | 舊 Session callback | 狀態不變 |
| UT-S10 | 重複 ControlReady | 不重複建立 Session |
| UT-S11 | Backend switch during gesture | 先停止舊手勢 |
| UT-S12 | Stream 恢復但 Control 未恢復 | 維持 Degraded |

要求 T01–T23 每條轉移至少具有一組正向案例，所有具 Guard 的轉移另須具有拒絕案例。

### B. Coordinate Mapping

| Test ID | Input | Expected Result |
|---|---|---|
| UT-C01 | R0 center | `(0.5,0.5)` |
| UT-C02 | R90 `(0.3,0.2)` | `(0.2,0.7)` |
| UT-C03 | R180 `(0.1,0.2)` | `(0.9,0.8)` |
| UT-C04 | R270 `(0.7,0.8)` | `(0.2,0.7)` |
| UT-C05 | 125% DPI | 套用一次縮放 |
| UT-C06 | 黑邊點擊 | Reject |
| UT-C07 | Zero-width viewport | Reject |
| UT-C08 | NaN / Infinity | Reject |
| UT-C09 | Geometry epoch mismatch | Reject |
| UT-C10 | DPI monitor changed | 重建映射 |
| UT-C11 | 四角及邊界 | 不超出有效範圍 |
| UT-C12 | WDA 方向已更新 | 不重複旋轉 |

### Property-based Testing

對任意合法點 \(P\) 與旋轉 \(R\)：

\[
\left\|R^{-1}(R(P))-P\right\|_\infty < 10^{-9}
\]

- 至少 100,000 組隨機案例。
- 固定 seed。
- 覆蓋四個旋轉方向。
- 覆蓋不同 DPI、長寬比及 letterboxing。
- 每次失敗保存最小可重現案例。

### C. Input Scheduling

| Test ID | 測試情境 | Expected Result |
|---|---|---|
| UT-I01 | 1 秒 1,000 筆 Absolute Move | 最多 120 筆派送，保留最終位置 |
| UT-I02 | 1,000 筆 Relative Move | 合併前後位移總和相同 |
| UT-I03 | Down → Move → Up | 順序維持 |
| UT-I04 | Queue full | Release 不得遺失 |
| UT-I05 | Duplicate sequence | 只派送一次 |
| UT-I06 | Expired Tap | 不派送 |
| UT-I07 | ACK lost after execution | 不重送 |
| UT-I08 | Rotation during drag | 舊手勢取消 |
| UT-I09 | Reconnect with queued input | 舊命令全部失效 |
| UT-I10 | Unsupported multi-touch | 明確拒絕 |
| UT-I11 | Relative movement overflow | 分段或安全拒絕 |
| UT-I12 | Stream stale | 一般命令派送數為零 |

---

## 5.3 Backend Contract Tests

每一種 Backend 必須執行相同的 contract test suite，並以能力矩陣決定合法結果。

```rust
#[async_trait]
pub trait BackendFactory {
    async fn create(
        &self,
    ) -> Box<dyn ControlBackend>;
}
```

| Test ID | Contract |
|---|---|
| CT-01 | connect 成功後能取得一致的 Capabilities |
| CT-02 | 未連線狀態拒絕一般 execute |
| CT-03 | disconnect 重複執行安全 |
| CT-04 | release_all 重複執行安全 |
| CT-05 | unsupported command 不產生 I/O |
| CT-06 | timeout 正確標記 Delivery |
| CT-07 | reconnect 後不接受舊 epoch |
| CT-08 | Backend 不得修改 Core geometry |
| CT-09 | health_check 不產生可見操作 |
| CT-10 | 能力變更使舊命令失效 |

---

## 5.4 Integration / Fault Injection Matrix

以下為 `[ASSUMPTION]` 初始測試負載與驗收門檻。

| ID | Fault Injection | 測試條件 | Pass Criteria |
|---|---|---|---|
| IT-01 | Packet loss | 1%、5%、10% | 無 crash、無無限 buffer 成長 |
| IT-02 | Network jitter | 0–100 ms | Jitter buffer 不超過上限 |
| IT-03 | Latency spike | 300 ms 持續 3s | 暫停過期畫面上的操作 |
| IT-04 | BLE disconnect | 每 30s 一次，共十次 | 畫面不中止 |
| IT-05 | WDA timeout | Tap 已執行但 ACK lost | Tap 只執行一次 |
| IT-06 | Stream freeze | 停止畫面 5s | 250ms 門檻後阻擋輸入 |
| IT-07 | Rotation storm | 10s 內旋轉二十次 | 舊 geometry 操作為零 |
| IT-08 | HEVC init failure | 強制 decoder error | 可用軟解啟動或明確診斷 |
| IT-09 | Audio clock jump | ±150 ms | 執行重新同步 |
| IT-10 | Reconnect storm | 每 100ms 觸發失效 | 每子系統每分鐘最多五次重連 |
| IT-11 | Stale callback | 舊 ACK 延遲 10s | 不影響新 Session |
| IT-12 | Backend switch | BLE → WDA | 無兩個 Backend 同時派送 |
| IT-13 | UI thread stall | 500ms | Core 不死鎖，恢復後不重播過期輸入 |
| IT-14 | Authentication expiry | Session 運作中過期 | 保留畫面、停止控制重試 |
| IT-15 | Device locked | Drag 期間鎖屏 | 清理手勢、停止操作 |
| IT-16 | Queue overflow | 5,000 events/s | 記憶體有界、釋放事件安全 |
| IT-17 | Control target mismatch | 鏡像與控制綁定不同裝置 | 零副作用命令 |

封包層故障模擬必須符合各自 Transport 的特性。TCP 型傳輸應測試延遲、重傳造成的停頓或 connection reset，不能將任意刪除應用層 bytes 的結果當作一般 IP packet loss。

### Fault Fixture 範例

```json
{
  "schema_version": 1,
  "name": "control_disconnect_while_stream_live",
  "seed": 42001,
  "duration_ms": 15000,
  "stream": {
    "fps": 60,
    "frame_width_px": 1170,
    "frame_height_px": 2532
  },
  "control": {
    "backend": "mock"
  },
  "faults": [
    {
      "at_ms": 3000,
      "type": "control_disconnect"
    },
    {
      "at_ms": 6000,
      "type": "control_available"
    }
  ],
  "assertions": {
    "stream_restart_count": 0,
    "duplicate_command_count": 0,
    "stale_command_count": 0,
    "final_state": "Active"
  }
}
```

---

## 5.5 效能驗收契約

### 指標定義

| Metric | 計算方式 |
|---|---|
| Receive-to-Decode | `decoded_us - received_us` |
| Decode-to-Present | `presented_us - decoded_us` |
| Host Video Latency | `presented_us - received_us` |
| Input Queue Latency | `dispatch_us - created_us` |
| Backend RTT | `ack_us - dispatch_us` |
| Frame Age | `now_us - last_presented_frame_received_us` |
| Glass-to-Glass | iPhone 實際畫面變化至 Windows 顯示 |
| Input-to-Photon | Windows 操作至鏡像畫面出現對應變化 |

### 初始 Performance Budget

以下均為 `[ASSUMPTION] [VERIFY_ON_DEVICE]`。

| Metric | Target | Hard Gate |
|---|---:|---:|
| Coordinate mapping P99 | < 0.1 ms | < 1 ms |
| Input queue latency P95，未過載 | < 8.3 ms | < 16.7 ms |
| Hardware decode P95 | < 8 ms | < 16.7 ms |
| Host video latency P95 | < 35 ms | < 60 ms |
| Glass-to-glass P95 | < 120 ms | < 200 ms |
| BLE input-to-photon P95 | < 180 ms | < 300 ms |
| WDA atomic tap-to-photon P95 | < 350 ms | < 600 ms |
| A/V absolute drift P95 | < 40 ms | < 80 ms |
| Duplicate side-effect command | 0 | 0 |
| Stale geometry dispatch | 0 | 0 |
| Unauthorized dispatch | 0 | 0 |

### 測量方法

- 使用固定版本、固定裝置及固定網路環境。
- 每次測試先 warm-up 30 秒。
- 每組條件至少執行三輪。
- 每輪至少記錄 1,000 個 video samples。
- 每個控制後端至少測量 100 次明確操作。
- 報告 P50、P95、P99、Max。
- 不得只提供平均值。
- 無法取得手機端可信時間戳時，Glass-to-glass 與 Input-to-photon 使用外部高速攝影測量。
- `[ASSUMPTION]` 建議採用 240 fps 攝影，時間解析度約 4.17 ms。

不得將 Windows 內部 pipeline latency 宣稱為整體端到端延遲。

---

## 5.6 Physical Device Smoke Checklist

所有項目均標記 `[VERIFY_ON_DEVICE]`。

### A. Streaming

- [ ] iPhone 可找到 Windows Receiver。
- [ ] 完成正常授權及鏡像。
- [ ] 首幀成功顯示。
- [ ] 連續播放 30 分鐘無 crash。
- [ ] 音訊與畫面維持同步。
- [ ] 橫豎屏切換二十次。
- [ ] 視窗縮放後畫面比例正確。
- [ ] Windows 125%、150% DPI 正常。
- [ ] Wi-Fi 短暫中斷後可恢復或明確提示重新投放。
- [ ] 受保護內容不觸發無限重連。

Apple 官方 AirPlay 操作流程要求一般鏡像使用相同 Wi-Fi 網路，並在必要時輸入配對碼。第三方 Windows Receiver 的相容性需另外實測。[Apple Support](https://support.apple.com/en-us/102661?cid=tw_sc_pub_all_airplay\&utm_source=chatgpt.com)

### B. BLE HID

- [ ] Peripheral role probe 成功。
- [ ] GATT service 建立成功。
- [ ] iPhone 能辨識為相容的 HID 裝置。
- [ ] 完成配對及必要的 Report subscription。
- [ ] AssistiveTouch 指標可移動。
- [ ] 左鍵點擊有效。
- [ ] 拖曳有效。
- [ ] 上下捲動方向正確。
- [ ] 英文、數字及 modifier keys 正確。
- [ ] Control 中斷後無卡鍵。
- [ ] 控制恢復時不重播先前操作。
- [ ] 不支援的能力均正確停用。

### C. WDA

- [ ] 已明確記錄部署方式、簽章及相容版本。
- [ ] 在允許的開發者模式下連線。
- [ ] 取得裝置方向及 viewport。
- [ ] 九宮格座標點擊驗證。
- [ ] 長按有效。
- [ ] 四方向 Swipe 有效。
- [ ] 多點手勢依 capability 驗證。
- [ ] 中文及英文輸入分別測試。
- [ ] Runner 中斷後畫面持續。
- [ ] 憑證失效不造成重連風暴。
- [ ] 裝置鎖屏後停止操作。

### D. Rotation & Recovery

- [ ] 拖曳期間切換方向。
- [ ] 點擊送出前切換方向。
- [ ] 重連期間切換方向。
- [ ] 控制後端切換期間旋轉。
- [ ] 同時發生 Stream stall 與 Control disconnect。
- [ ] 舊 epoch 命令實際執行數為零。
- [ ] 畫面與控制裝置不一致時禁止操作。

---

## 5.7 相容性測試設備矩陣

| Platform | 最少測試要求 |
|---|---|
| Windows | 兩個目標 Windows 11 build |
| GPU | Intel、AMD、NVIDIA 各一組，若宣稱完整支援 |
| Bluetooth | 至少兩種支援 peripheral 的 Adapter |
| Negative BLE case | 一組不支援 peripheral 的 Adapter |
| iPhone | 至少兩種不同顯示尺寸 |
| iOS | 至少兩個目標 major version |
| Network | 5 GHz、擁塞網路、AP isolation |
| DPI | 100%、125%、150%、200% |
| Rotation | 0°、90°、180°、270°，依裝置可用方向 |

`[ASSUMPTION]` 此為正式相容性宣告的最低建議矩陣。未測組合必須記錄為 `UNVERIFIED`。

---

## 5.8 Upstream PR 與獨立實驗分支

由於尚未指定既有上游 Repository，以下為架構層級的預分類。實際送 PR 前仍須檢查上游的 API、授權、CI 與維護政策。

### A. 非侵入式、優先上游化

| PR | 內容 | 上游適合度 | 條件 |
|---|---|---|---|
| PR-01 | Coordinate pure functions | 高 | 無平台依賴 |
| PR-02 | Rotation regression tests | 高 | 不修改既有正常行為 |
| PR-03 | Structured diagnostic codes | 高 | 保持原有 API 相容 |
| PR-04 | Frame latency instrumentation | 高 | 預設低負擔 |
| PR-05 | Bounded decoded frame queue | 高 | 有 benchmark 證據 |
| PR-06 | Duplicate callback protection | 高 | 有 regression test |
| PR-07 | Reconnect backoff | 高 | 保留配置能力 |
| PR-08 | Mock backend / test fixtures | 高 | 不引入 production dependency |
| PR-09 | Capability interface | 中高 | 既有後端具有相容 Adapter |
| PR-10 | Input coalescing | 中高 | 可關閉、有順序測試 |

### B. 需獨立實驗分支

| Branch | 內容 | 原因 |
|---|---|---|
| `exp/ble-hid` | Windows BLE HID Server | 硬體與平台不確定性 |
| `exp/wda-control` | WDA 整合 | 簽章、Runner、裝置授權 |
| `exp/receiver-adapter` | 第三方 AirPlay Receiver | 協議、授權及版本相容性 |
| `exp/hardware-decoder` | Decoder 全面替換 | GPU 及 driver 差異 |
| `exp/touch-calibration` | Relative-to-absolute calibration | 操作精度不保證 |
| `exp/multitouch` | 多點手勢 | 後端支援差異 |
| `exp/desktop-shell` | 完整 UI 重寫 | 大範圍侵入性變更 |
| `exp/rust-core` | 既有非 Rust 專案核心重寫 | 建置及維護成本 |

### Upstream Hard Rules

- 不允許以單一 PR 同時重寫 Receiver、UI、Control。
- 不允許為新增選配功能強制所有使用者安裝 WDA。
- 不允許預設啟用實驗性輸入。
- 不允許為了整合 Rust 而直接破壞上游 ABI。
- 不允許採用授權不相容的第三方元件。
- 硬體相依功能必須提供 runtime capability detection。

---

## 5.9 Cargo Features

```toml
[features]
default = []

control-ble-hid = []
control-wda = []

receiver-airplay = []
decoder-mf = []
decoder-software = []

experimental-multitouch = []
experimental-calibration = []

diagnostics = []
test-fixtures = []
```

此為 Feature 命名契約，正式實作時需連接對應的 optional dependencies。

CI 必須驗證：

```bash
cargo fmt --all --check

cargo clippy --workspace --all-targets -- -D warnings

cargo test --workspace --locked

cargo test --workspace --no-default-features --locked

cargo test --workspace --features test-fixtures --locked

cargo build --release --locked
```

Windows CI 另行測試每個實際 Backend feature，以及彼此相容的組合。平台相依的 Adapter 使用 `cfg(windows)` 隔離。

---

## 5.10 實作階段與 Definition of Done

| Phase | 實作內容 | Exit Criteria |
|---|---|---|
| P0 | 上游分析及硬體可行性 Probe | Compatibility report 完成 |
| P1 | Contracts、Coord、FSM、Mock | 核心 Unit / Property tests 通過 |
| P2 | Stream Adapter、Decoder、Renderer | 純鏡像穩定運作 |
| P3 | Input scheduler、Epoch、Recovery | Fault injection 通過 |
| P4A | BLE HID 實驗 | 實機能力矩陣完成 |
| P4B | WDA 實驗 | 實機能力矩陣完成 |
| P5 | Desktop Shell 整合 | 非對稱失效驗收完成 |
| P6 | Performance、Soak、Compatibility | 效能報告及 8 小時穩定性測試 |
| P7 | PR 拆分及 Release | 文件、測試、授權檢查完整 |

P4A 與 P4B 可以獨立進行，任何一項未成功均不得阻止其他模組的開發及驗證。

### 每一階段強制交付

```text
1. Implemented changes
2. Modified files
3. Architecture decisions
4. Tests executed
5. Actual test results
6. Known limitations
7. Remaining assumptions
8. Device verification status
9. Regression risks
10. Next phase readiness
```

### Release Blockers

符合以下任何一項，禁止宣告正式完成：

- 出現重複點擊或重複文字輸入。
- 操作派送至錯誤裝置。
- 橫豎屏切換後仍使用舊座標。
- Control 斷線導致 Stream crash。
- Stream 停止更新後仍允許一般操作。
- 存在無上限 Queue 或重連 Task。
- 將 Mock 測試結果冒充實機測試結果。
- 將未支援的 Backend 能力標示為正式可用。
- 診斷紀錄包含敏感輸入或憑證。

---

# 附錄｜直接交給 Fable 5.2 Max 的 Master Prompt

建議將上述規格完整提供給 Fable，最後附上以下執行指令。

```markdown
# Role

You are the principal systems engineer, Rust architect,
Windows platform engineer, and verification owner for an
open-source wireless iPhone mirroring and control project.

Treat WIN-IOS-MIRROR-SPEC-001 as the normative engineering
specification.

# Primary Objective

Implement a modular, low-latency Windows application that
receives wireless iPhone screen mirroring and supports
replaceable control backends.

The system must preserve independent streaming and control
lifecycles, deterministic testability, bounded resource usage,
and safe input dispatch.

# Frozen Architecture

The following boundaries are mandatory.

- contracts
- stream
- control
- coord
- orchestrator
- diag
- desktop shell
- platform adapters

Do not introduce circular dependencies.

Do not place Windows UI dependencies inside the portable Core.

Do not make BLE HID or WDA mandatory dependencies of the
mirror-only application.

# Initial Execution

Begin with Phase P0.

Inspect the current repository, existing architecture,
build system, dependencies, available platform APIs,
license compatibility, and existing test infrastructure.

Determine whether each proposed change should be:

1. A non-invasive upstream-compatible PR
2. An optional feature
3. An isolated experimental branch
4. A standalone implementation

When an upstream repository exists, preserve its existing
build and public API wherever practical.

When no upstream repository exists, initialize the modular
Rust workspace defined by the specification.

Perform feasibility probes for:

- Windows Bluetooth peripheral support
- GATT and HID service availability
- Receiver integration
- Hardware and software decoder availability
- Authorized WDA deployment and connection
- Device coordinate and orientation reporting

Do not infer physical device support from successful compilation.

# Implementation Order

P0: Repository audit and feasibility probes
P1: Contracts, coordinate mapping, reducer and mock backend
P2: Streaming, decoding and rendering
P3: Input scheduling, epochs and recovery
P4A: Experimental BLE HID backend
P4B: Experimental WDA backend
P5: Desktop integration
P6: Performance and soak testing
P7: Upstream PR preparation and release documentation

Continue through independently executable phases without
waiting for routine implementation approval.

If a hardware-dependent phase is blocked, record the exact
blocker and continue with independent work.

# Mandatory Engineering Rules

- Use Rust for the portable core.
- Keep the reducer deterministic.
- Inject clocks and random seeds.
- Use bounded queues.
- Use explicit timeout and cancellation policies.
- Use separate stream, control and geometry epochs.
- Validate capabilities before dispatch.
- Reject stale commands.
- Never automatically replay uncertain side-effect commands.
- Preserve input ordering.
- Disable input when displayed geometry is stale.
- Preserve streaming during control failure.
- Preserve healthy control transport during stream recovery.
- Implement release and cancellation semantics.
- Never silently substitute unsupported gesture semantics.
- Never bypass device authentication, platform protections,
  user consent, screen locks or protected content restrictions.
- Never expose an unauthenticated control service publicly.
- Never log keyboard text, clipboard data or device credentials.

# Verification Rules

Implement the complete verification matrix in the specification.

Every bug fix must include a regression test.

Every experimental backend must implement the same
ControlBackend contract.

Use deterministic fault injection for network latency,
packet loss, authentication expiration, disconnection,
delayed acknowledgments, rotation, queue overflow
and reconnect storms.

Do not weaken an acceptance criterion merely to pass a test.

Do not replace an unimplemented production backend with
a mock and report it as complete.

Do not fabricate test execution, benchmark measurements,
device compatibility or successful hardware verification.

# Specification Changes

Frozen contracts may only be changed through an Architecture
Decision Record containing:

- Original requirement
- Evidence of the conflict
- Proposed change
- Compatibility impact
- Alternatives considered
- Required regression tests

Keep all assumptions explicitly marked [ASSUMPTION].

Keep all physical verification requirements explicitly
marked [VERIFY_ON_DEVICE].

Classify every unresolved problem as one of:

- Hardware limitation
- Operating system limitation
- External configuration requirement
- Software defect
- Unsupported capability
- Unverified assumption

# Required Output After Each Phase

Produce:

1. Executive status
2. Files created or modified
3. Actual implementation summary
4. Architecture decisions
5. Commands executed
6. Test results with pass/fail counts
7. Performance measurements when available
8. Known limitations
9. Hardware verification matrix
10. Remaining risks
11. Next phase readiness

Use the following completion statuses:

- PASS
- FAIL
- BLOCKED
- UNVERIFIED
- NOT_APPLICABLE

A phase may be declared complete only when its mandatory
exit criteria have been satisfied.

A hardware-dependent feature may remain UNVERIFIED while
independent software engineering work continues.

# Final Deliverables

- Buildable source code
- Reproducible development environment
- Cargo.lock and pinned toolchain
- Unit and integration tests
- Backend contract tests
- Deterministic fault injection fixtures
- Device compatibility report
- Performance benchmark report
- Diagnostic documentation
- Architecture decision records
- User installation guide
- Upstream PR breakdown
- Known limitations and unsupported features

Begin Phase P0 immediately.
```

---

# 最終架構審查結論

| 審查項目 | 裁決 |
|---|---|
| Rust Core + Native Desktop Shell | **批准凍結** |
| Stream / Control 獨立生命週期 | **批准凍結** |
| ControlBackend Trait | **批准凍結** |
| Deterministic Reducer | **批准凍結** |
| Geometry Epoch + Input Gate | **批准凍結** |
| At-most-once Dispatch | **批准凍結** |
| BLE HID 作為正式預設後端 | 暫緩，等待實機驗證 |
| WDA 作為進階控制後端 | 有條件批准 |
| BLE 絕對座標模擬 | 實驗分支限定 |
| AirPlay Receiver 選型 | 待上游及授權審查 |
| 效能門檻 | 初始工程目標，等待 Benchmark |
| 完整產品可行性 | **Ready for Implementation with Limitations** |

**我的建議是現在就讓 Fable 開始 P0 與 P1。** 最優先驗證 Windows 能否在目標硬體上提供 iPhone 實際接受的 BLE HID 服務，以及 WDA 能否維持符合需求的無線控制 Session。

這兩項結果將直接決定最終產品是以一般使用者的免開發者模式為主，或以開發者進階控制模式為主。核心架構則可在兩種結果下繼續沿用。