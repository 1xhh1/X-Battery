---
name: adapt-peripheral
description: 为 X-Battery 适配新的无线/有线外设（鼠标、键盘、耳机、手柄）电量读取或 DPI/回报率控制。当用户要求为某款外设新增支持、抓包逆向协议、接入 readonly_table 或新增独立后端时，严格按本流程执行。
---

# X-Battery 外设适配标准工作流

本技能用于指导任意 Coding Agent 在用户本机上，以**实证协议、严格门禁、零冲突、可回归、真机可验证**的方式，为 `X-Battery` 适配新的外设型号。

## 硬性红线（开始前必读）

1. **禁止盲猜协议或盲发未知写包**：向设备发送任何非标准命令前，必须先拿到实证依据（官方桌面驱动解包、官方 WebHID 源码、兼容开源实现或本机抓包）。绝不向未知 HID 接口随机 fuzz 写入命令，以免误刷板载配置或触发设备异常。
2. **严守开源许可证边界**：本项目采用 `GPL-3.0-only`。参考外部开源代码时，仅允许参考 GPL-3.0 兼容许可（如 GPL-3.0、MIT、BSD、Apache-2.0、WTFPL）；**严禁**从 `AGPL-3.0`、`GPL-2.0-only` 或闭源反编译源码中直接复制代码。
3. **零冲突门禁**：不得抢占或破坏已有后端负责的 `VID:PID` / `UsagePage` 通道；所有新通道必须限定精确 `UsagePage:Usage`、报告容量及（适用时的）描述符 Report ID / 接口编号 `MI_xx`。
4. **诚实数据口径**：
   - 不把全零帧、请求原样回显、未确认语义的 `0%` 当作有效电量；
   - 分档估算或电压曲线换算必须标记为估算值（界面显示 `≈`）；
   - 不确定的充电位保持 `charging: None`，绝不猜满电；
   - 失败/超时不续期旧采样，静默不伪造离线。
5. **保持轻量与规范**：不新增非必要第三方 crate；所有新增代码注释、Docstring 与文档说明默认使用规范简体中文（遵循仓库既有约定）。

---

## 步骤 1：编译并零发包探测本机外设

环境要求：Windows 10/11 x64，Rust `stable-x86_64-pc-windows-gnu` 工具链与 MinGW-w64 `gcc`。

先编译主程序（若尚未构建）：

```powershell
cargo build --release --locked
```

然后用刚编译出的 `target\release\x-battery.exe` 执行**纯只读探测**（零写包）。注意 `x-battery.exe` 为 Windows GUI 子系统程序，在 PowerShell 中调用 CLI 子命令时请接 `| Out-String` 以同步等待并捕获标准输出：

```powershell
# 1. 列出本机所有已接入的 HID 接口、VID:PID、MI/Col、UsagePage:Usage、报告长度与三向 Report ID
.\target\release\x-battery.exe hid-probe | Out-String

# 可按厂商 VID 或仅厂商通道（UP >= 0xFF00）过滤，例如：
.\target\release\x-battery.exe hid-probe --vendor-only | Out-String
.\target\release\x-battery.exe hid-probe --vid 1532 | Out-String

# 2. 检查当前是否已被 X-Battery 现有后端识别及读出电量
.\target\release\x-battery.exe devices | Out-String

# 3. 导出脱敏综合诊断报告（含蓝牙与现有探针结果）
.\target\release\x-battery.exe device-report --probe | Out-String
```

### 探测结果检查点
- 记录目标外设的 `VID:PID`、产品名、每个候选厂商接口的 `MI_xx`、`Colxx`、`UP:U`、`len(in, out, feat)` 与 `in_ids / out_ids / feat_ids`。
- 若 `# Skipped interfaces` 列表中出现目标设备的控制接口（如 `access denied` / 被占用），提示用户**先退出官方驱动软件**再重试探测。
- 若为**纯蓝牙设备**且 Windows 系统已提供电量，优先检查 `src/backends/bluetooth.rs` 是否已自动覆盖，无需重复写 HID 协议。

---

## 步骤 2：仓库查重与冲突排查

在写任何代码前，先全仓搜索目标 `VID` 与 `PID`：

```powershell
git grep -i "<4位十六进制VID或PID>" src/backends/
```

逐项确认：
- 是否已有独立后端占用了该 `VID`（例如 `src/backends/gearhub.rs`、`vgn_ry.rs`、`inphic_in9.rs`、`thunderobot.rs`、`steelseries_mouse.rs`、`corsair_mouse.rs` 等）；
- 是否已在 `src/backends/readonly_table.rs` 中存在同家族协议或通配项（如 `pid: 0`）。若新增精确 `PID` 条目且存在同 `VID` 通配条目，**精确条目必须排在通配条目前面**，并补充优先级单元测试验证。

---

## 步骤 3：获取实证协议

按优先级获取并核实完整帧格式（至少命中一种可靠实证来源）：

1. **官方桌面驱动解包**：检查用户本机已安装的官方驱动目录（常见为 Electron `resources/app.asar`、本地 JS/JSON 协议表、配置文件或开源固件仓库）。
2. **官方 WebHID 网页驱动**：分析网页驱动中公开的 HID 报告收发逻辑（Report ID、命令字节、校验和、电量/充电/在线偏移）。
3. **兼容开源项目实证**：检索 GPL-3.0 兼容的开源外设驱动或协议文档，交叉核对 `VID:PID` 与帧格式。
4. **本机抓包验证**：若无现成文档，使用 Wireshark + USBPcap 捕获官方驱动读取电量时的 HID 交互，并对照官方软件界面上当前显示的真实电量、插拔充电线和开关机状态确认每个字节的含义。

进入编码前必须明确以下 6 项：
- **通道**：`VID:PID`、`UsagePage:Usage`、可选 `MI_xx`、Windows 侧 `input_len / output_len / feature_len`（注意 Windows HID 报告长度包含首字节 Report ID 槽）。
- **传输方式**：`Output + Input` / `Control Output + Input` / `GetFeature` / `SetFeature + GetFeature` / `Passive Input`（只读监听）。
- **查询帧与校验**：完整请求字节及校验和规则（如累加和、异或、CRC16 等）。
- **回复校验**：回复头回显、命令字节匹配、最小有效长度、校验和检查、拒绝原样请求回显与全零占位帧。
- **电量与充电编码**：精确 `0–100%` 还是分档/电压估算（用 `estimated_battery`）、充电位哪些值表示放电/充电/已充满、未知值保持 `None`。
- **离线/休眠语义**：是否有明确离线/休眠码（返回 `Parsed::Offline` 立即清旧值）；若无明确离线码，超时/静默返回 `None`（不伪造离线、不续期旧样本）。

---

## 步骤 4：选择正确接入架构并编码

### 路径 A：只读电量 / 充电 / 离线（优先推荐）

绝大多数只需读取电量的鼠标、键盘、耳机、手柄，统一接入声明式表驱动后端：`src/backends/readonly_table.rs`。

1. 先检查现有 `ProtoKind` 是否已有完全一致的公模协议家族（如 `CompxA`、`CompxB`、`Sinowealth65B`、`NordicMouse`、`KeychronTelink`、`RongYuanF7`、`CorsairBragi` 等）：
   - **能直接复用**：只需在 `TABLE` 合适位置追加 `ProtoEntry`（注意精确 PID 排在通配前）。
   - **新协议家族**：
     1. 在 `ProtoKind` 枚举新增变体；
     2. 在 `TABLE` 添加精确 `ProtoEntry`；
     3. 在 `capacities_match` 中添加严格的 `(input_len, output_len, feature_len)` 容量门禁；
     4. 编写纯函数请求构建器（`build_*`）与纯函数回复解析器（`parse_*`）；
     5. 在 `query_entry` 中接入对应传输调用（只读查询，遵守超时预算与最大帧数上限）。

### 路径 B：需要 DPI / 回报率读写或复杂状态机

仅当已实证可靠的 DPI / 回报率读写协议，或需要复杂多步交互时，新增独立后端：

1. 参考 [src/backends/steelseries_mouse.rs](../../../src/backends/steelseries_mouse.rs) 或 [src/backends/corsair_mouse.rs](../../../src/backends/corsair_mouse.rs) 的模块结构与错误处理；
2. 在 `src/backends/mod.rs` 注册 `BackendId` 与发现/轮询/写入分发，并同步更新 `src/feedback.rs`、`src/feedback/software.rs`（必要时更新 `src/ui/pages/mod.rs` 与 `src/gui.rs` 的能力门禁）；
3. 若从 `readonly_table.rs` 升级为独立读写后端，**必须移除 `readonly_table.rs` 中的重复表项**，避免出现重复设备卡片；
4. 写入前必须确认设备在线；全程保持原生硬件模式（禁止切入软件灯控模式导致灯光冻结）；固件无读回接口时绝不伪造当前值。

---

## 步骤 5：补齐单元测试与同步文档

### 单元测试（缺一不可）
在对应模块（如 `src/backends/readonly_table.rs` 的 `#[cfg(test)] mod tests`）补齐覆盖：
- 正常放电帧（含实机或实证向量）；
- 充电中 / 已充满帧（若协议支持）；
- 明确离线 / 休眠帧（若协议支持）；
- 异常帧拒绝：短帧、错误头、坏校验和、原样请求回显、全零帧、越界百分比（> 100）；
- 门禁与优先级测试：`match_entry` 验证正确命中、`capacities_match` 拒绝错误报告长度、且不与同 VID 既有后端或通配项冲突。

### 文档同步
按实际能力与验证状态同步更新以下 4 个文档：
- `docs/COMPATIBILITY.md`（中文兼容详情）
- `docs/COMPATIBILITY.en.md`（英文兼容详情）
- `README.md`（中文品牌范围表）
- `docs/README.en.md`（英文品牌范围表）

若某型号已在本机实机验收，准确写明实际验证通过的场景与连接方式；未验证的场景（如多接收器、官方软件共存、极限低电量等）如实标注待验证。

---

## 步骤 6：静态检查、回归构建与真机实测

### 1. Clippy 静态检查（必须 0 警告）

```powershell
cargo clippy --locked --all-targets -- -D warnings
```

### 2. 全量单线程回归测试与 Release 构建

```powershell
powershell -File tools/build-release.ps1
```

> 说明：Windows GNU 工具链下优先通过 `build-release.ps1` 或 `--release` 目标运行单线程单测（`--test-threads=1`），避免多线程竞争全局测试状态；清理所有临时调试文件，不要残留到仓库中。

### 3. 真机实测验收清单（必须逐项执行并向用户汇报结果）

使用刚编译出的 `target\release\x-battery.exe`（可先运行 CLI，再启动 GUI 确认卡片与任务栏显示）：

```powershell
.\target\release\x-battery.exe devices | Out-String
```

逐项验证并记录实测观测值：
1. **电量准确性**：正常无线状态下读出的电量百分比（及充电状态）与官方驱动/设备指示一致；
2. **充放电切换**：接上充电线后正确切换为充电状态、拔掉充电线后恢复放电状态，无误报 `0%` 或卡死旧值；
3. **休眠 / 关机与唤醒重连**：关闭外设电源或静置进入休眠后，状态能正确离线或停止续期旧样本；重新开启 / 晃动唤醒后自动恢复读数；
4. **热插拔与共存**：拔出再重新插入接收器可自动恢复识别，连续多轮轮询期间鼠标/键盘/耳机输入无卡顿、无异常断连。

---

## 完成汇报格式

全部通过后，向用户简明汇报：
1. 适配设备信息（型号、连接方式、`VID:PID`、接口 `UP:U` 与报告容量）；
2. 协议实证来源与帧格式要点；
3. 修改文件清单与 Clippy / 全量单元测试结果；
4. 真机实测结果表（电量、充电、休眠/重连、热插拔逐项勾选）；
5. 建议的提交说明（如 `feat: add <品牌 型号> battery support`），提示用户确认后即可提交 PR 贡献回上游仓库。
