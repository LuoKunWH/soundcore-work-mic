<div align="center">

# 录音豆麦克风 · soundcore-work-mic

**把 [soundcore Work](https://www.soundcore.com/) 录音豆（D3200）变成你的 Windows 无线桌面麦克风**

纯 Rust 原生 · `0.87 MB` 单文件 · `~1.5 MB` 待机内存 · Windows 11 原生实时毛玻璃

[![Release](https://img.shields.io/github/v/release/LuoKunWH/soundcore-work-mic?color=4E7CFF&label=Release)](https://github.com/LuoKunWH/soundcore-work-mic/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4)](#运行环境)
[![Binary](https://img.shields.io/badge/Binary-0.87%20MB-1FAA59)](#性能与架构)
[![Idle RAM](https://img.shields.io/badge/Idle%20RAM-~1.5%20MB%20(1%20thread)-1FAA59)](#性能与架构)
[![License](https://img.shields.io/badge/License-MIT-7B8494)](LICENSE)

<br/>

![控制面板与整理录音窗口实机截图](docs/images/hero-showcase.png)

*Windows 11 真机实拍（`v1.0.0`）：左侧为托盘控制面板，右侧为无边框磨砂「豆里的录音」窗口*

</div>

---

## 这是什么？

`soundcore-work-mic` 是一个极度轻量的 Windows 系统托盘工具：通过录音豆（**soundcore Work / D3200**）的蓝牙协议实时接收音频，经官方 **VB-CABLE** 虚拟声卡输入到腾讯会议、飞书、Teams、Zoom、OBS 或任何录音软件中，让你直接把夹在衣领上的录音豆当成高品质无线麦克风使用。

> **免责声明**：本项目为独立开源工具，与安克（Anker）/ soundcore 无官方合作或从属关系。音频全程仅在本地流转，**不落盘、不转写、不联网**。

---

## 核心特性

- **极致轻量，用完即收**：单个 `.exe` 仅 **`0.87 MB`**（含静态 `libopus`、蓝牙加密与完整 UI），无需 Python 或 WebView2；打开毛玻璃窗口或结束桥接后，后台常驻稳定回落至 **`~1.5 MB` 私有内存、`1` 个线程、零图形/蓝牙 DLL 驻留**。
- **Windows 11 原生实时毛玻璃**：基于 `Windows.UI.Composition` 的 `HostBackdropBrush` + `GaussianBlur` + 饱和度提亮与 Direct2D/DirectWrite 自绘，兼具柔和圆角、细亮边与环境阴影（系统关闭透明效果时自动回退为模糊抓屏）。
- **无感自动切麦**：按下录音豆开始传声时自动将系统默认/通信麦克风切到 `CABLE Output`；停止桥接或退出时自动还原为原来的系统麦克风，也支持在面板内随时一键手动切换并实时查看当前默认录音设备。
- **录音管理与蓝牙流式试听**：默认开启「停后删录音」，自动清理当麦克风时产生的设备内录音；也可在独立「豆里的录音」窗口中批量筛选、确认删除，或在非桥接状态下通过当前扬声器/耳机直接试听录音（不写文件）。
- **克制、透明、安全**：只做麦克风桥接与用户明确授权的录音整理，不改固件、不解绑、不碰系统默认扬声器、不发送物理开始/停止录音指令。

---

## 性能与架构

以下为 Windows 11 笔记本上完成**完整蓝牙桥接传声 + 开关毛玻璃面板 + 开关整理录音窗口**后的真机实测数据：

| 指标 | Python `v0.3.4` | 早期 Rust 预览版 | **`v1.0.0`（当前正式版）** |
| :--- | :--- | :--- | :--- |
| **单文件体积** | ~30 MB+（含运行时） | ~4 MB+ | **`0.87 MB`**（910 KB） |
| **用过后常驻私有内存** | ~40 MB | 195.2 MB | **`~1.5 MB`** |
| **用过后常驻工作集 (WS)** | ~40 MB | 212.2 MB | **`~0.2 – 1.8 MB`**（窗口关闭后主动收缩） |
| **待机常驻线程数** | ~10+ | 40+ | **`1`** |
| **点击托盘弹出面板延迟** | — | — | **`~66 ms`** |
| **待机重型 DLL 驻留** | Python / Tk | D2D / WARP / WinRT | **无**（零图形、零蓝牙、零输入法注入） |

> **为什么这么省？**  
> 程序虽仍是单个 `soundcore-work-mic.exe`，但内部采用了**极简常驻托盘壳 + Job Object 绑定的按需子进程架构**，并对图形/COM/WinRT 库启用 `/DELAYLOAD`、启动即调用 `ImmDisableIME` 阻断第三方输入法注入。毛玻璃窗口关闭或桥接停止后，对应子进程退出，操作系统瞬间 100% 回收所有图形、音频与蓝牙栈内存。

---

## 快速开始

### 1. 安装官方 VB-CABLE（只需一次）

本仓库不捆绑虚拟声卡驱动，请直接从 VB-Audio 官方页面下载（Donationware）：

👉 **[https://vb-audio.com/Cable/](https://vb-audio.com/Cable/)**（请选择标准版 `VB-CABLE`，不要安装 A+B / C+D 套件）

1. 解压下载的压缩包，以**管理员身份**运行安装程序。
2. **安装完成后务必重启电脑**。
3. 重启后打开 Windows「系统 → 声音」核对一下：
   - **输出（播放）设备**：请确认是你的电脑扬声器或耳机（VB-CABLE 安装程序有时会把默认播放改成 `CABLE Input`，请手动改回，否则电脑会没声音）。
   - **输入（录音）设备**：无需手动改，本程序会在开始传声与停止桥接时自动切换。

### 2. 下载并运行

1. 前往 **[Releases](https://github.com/LuoKunWH/soundcore-work-mic/releases)** 下载最新压缩包并解压（或按下方[从源码构建](#从源码构建)自行编译），确保 `tray_icons` 文件夹与 `soundcore-work-mic.exe` 在同一目录。
2. 直接双击运行 `soundcore-work-mic.exe`（**不需要管理员权限**）。
3. 图标会出现在屏幕右下角任务栏托盘区（如被折叠在 `^` 中，可拖到外面方便点击）。程序为单实例运行，再次双击会自动呼出控制面板。

---

## 使用指南

### 桥接为无线麦克风

1. **先断开手机**（飞书、soundcore App 等）与录音豆的蓝牙连接，将录音豆放在电脑附近。
2. 左键或右键点击右下角托盘图标，在弹出的毛玻璃面板中点击 **开始桥接**。
3. 观察托盘图标的颜色与图案变化：

<div align="center">

![托盘状态说明](docs/images/tray-states.png)

</div>

| 图标状态 | 含义 | 下一步操作 |
| :--- | :--- | :--- |
| **灰色横线** | 未连接 / 已停止 | 点击面板中的 **开始桥接** |
| **橙色三点** | 正在扫描或连接录音豆 | 等待几秒即可 |
| **蓝色圆点** | 已连接，等待录音 | **按一下录音豆上的物理录音键** |
| **绿色声波** | 正在实时传声 | 对着录音豆说话即可（标题旁显示计时） |

4. **自动切麦**：图标变绿开始传声后，系统默认与通信麦克风会自动切到 `CABLE Output`；如果某个会议软件单独指定了固定麦克风，请在该软件的音频设置中手动选择 **`CABLE Output`**。
5. **暂停与恢复**：传声途中按录音豆按键暂停，图标回到蓝色但蓝牙连接不断；再按一下录音键即可继续传声。
6. **结束使用**：在面板中点击 **停止桥接**（系统默认麦克风自动切回电脑原麦克风），再按一下录音豆上的按键结束设备本地录音。点面板外部、再点一次托盘图标或按 `Esc` 收起面板，不会退出托盘。

---

### 整理录音与蓝牙试听

录音豆在充当麦克风时会在设备内部留下一份录音文件。本程序提供两种清理方式和离线试听功能：

- **停后删录音（默认开启）**：在控制面板一键开关。开启后，仅当本次桥接传过声的那条录音在豆上结束时，程序会自动将其从豆里删除并二次校验列表；若当时未能删成，会在下次开始桥接时自动补删。**不会碰你平时独立录制的其他文件。**
- **「豆里的录音」管理窗口**：点击控制面板底部的 **整理录音** 打开，可在非桥接状态下查看所有录音的开始时间、时长与「麦克风」标记，支持单选、**全选**、**选麦克风录的**、**删除所选**与**一键清理全部录音**（所有删除前均有明确数量与来源确认弹窗，正在录制的条目受保护不可删）。
- **蓝牙流式试听**：在「豆里的录音」窗口中点击某一行或其右侧 **播放** 即可通过当前电脑扬声器/耳机试听（不写入 `CABLE Input`，不落盘，不修改默认音频设备）。支持查看读取/播放进度，以及 **暂停 / 继续 / 停止**。

<div align="center">

![豆里的录音窗口试听界面](docs/images/recordings-preview.png)

*「豆里的录音」试听状态：显示实时读取进度、播放位置与暂停/停止控制，试听期间自动锁定删除与刷新按钮*

</div>

> **提示**：受低功耗蓝牙带宽限制，试听一小时录音大约需要十几分钟，短录音会快很多；删除操作不可恢复，首次使用建议先选一条测试录音验证。

---

## 从源码构建

程序使用 Rust 编写，托盘与实时音频桥接仅支持 Windows。

### 环境要求

- Rust 工具链（`x86_64-pc-windows-msvc` 或 `x86_64-pc-windows-gnu`）
- 静态链接库 `libopus`（通过环境变量 `OPUS_LIB_DIR` 指定目录）

### 编译与离线自检

```powershell
# 指定静态 libopus 目录并编译发行版（生成约 0.87 MB 单文件 exe）
$env:OPUS_LIB_DIR = "C:\path\to\opus\lib"
cargo build --release

# 运行单元测试与离线协议自检（不打开蓝牙、不触碰音频设备）
cargo test
.\target\release\soundcore-work-mic.exe --self-test
.\target\release\soundcore-work-mic.exe --version
```

交叉编译示例（Linux → Windows GNU）：

```bash
OPUS_LIB_DIR=/path/to/opus/lib cargo build --release --target x86_64-pc-windows-gnu
```

将编译生成的 `target/release/soundcore-work-mic.exe` 与仓库内的 `tray_icons` 文件夹放在同一目录即可运行。

> 注：早期 Python 历史版本源码仍保留在 Git 标签 [`v0.3.4`](https://github.com/LuoKunWH/soundcore-work-mic/tree/v0.3.4) 中，当前主分支为纯 Rust 实现。

---

## 运行环境

| 项目 | 已验证环境 |
| :--- | :--- |
| **操作系统** | Windows 11 64 位（24H2 / 26200+），需开启电脑蓝牙（Windows 10 x64 理论兼容） |
| **硬件设备** | soundcore Work（型号 `D3200`），固件 `4.92.3.06`（设备字段 `04.92`） |
| **虚拟声卡** | 官方 VB-CABLE `VBCABLE_Driver_Pack46` |
| **运行权限** | 仅安装 VB-CABLE 需管理员并重启；运行本程序**无需管理员权限**，但需在 Windows 隐私设置中允许应用使用蓝牙与麦克风 |

本程序走录音豆专有 BLE 协议，不支持 macOS / Linux 托盘运行，也不将录音豆模拟为经典蓝牙耳机。

---

## 常见问题

<details>
<summary><b>找不到录音豆，或开始桥接后很快停止？</b></summary>

1. 确认电脑蓝牙已开启，录音豆电量充足且靠近电脑。
2. 确认**手机端已断开**（飞书、soundcore App 等同一时间只能有一台设备连接录音豆）。
3. 确认已安装官方标准版 VB-CABLE 且安装后重启过电脑。
4. 录音豆断开后随机蓝牙地址可能变化，本程序每次都会自动重新扫描最近一台，无需手动填地址。

</details>

<details>
<summary><b>图标变蓝了，但系统里 CABLE Output 没有声音波动？</b></summary>

蓝色圆点表示「蓝牙已连上，等待按下录音键」。请按一下录音豆上的物理录音键，待托盘图标变为**绿色声波**后再说话。若开始桥接时豆本身已在录音却停在蓝色，请先按一下停掉再按一次开始。

</details>

<details>
<summary><b>图标已经是绿色，但会议软件里对方听不到声音？</b></summary>

请检查该软件自身的麦克风设置是否固定选了笔记本自带「麦克风阵列」，将其改为 **`CABLE Output`**，并确认 Windows「隐私和安全性 → 麦克风」已允许该软件访问麦克风。

</details>

<details>
<summary><b>装完 VB-CABLE 后，电脑扬声器没声音了？</b></summary>

VB-CABLE 安装程序有时会把默认播放设备改为 `CABLE Input`。请打开 Windows「系统 → 声音」，将默认输出设备改回你的电脑扬声器或耳机。若默认播放仍停留在 `CABLE Input`，本程序的试听功能也会拒绝播放以防无声。

</details>

<details>
<summary><b>替换新版 exe 后界面版本号没变？</b></summary>

本程序单实例运行。请先在托盘控制面板中点击 **退出**（或在任务管理器结束 `soundcore-work-mic.exe`），再重新启动新版 exe。面板右上角与同目录 `tray.log` 均会显示当前运行的版本号与提交编号（如 `v1.0.0 · xxxxxxx`）。

</details>

---

## 程序不会做的事

- **不升级固件、不解绑设备**：豆里的录音只会在两种明确情况下删除——开启「停后删录音」时由本程序当麦克风传过声的条目，以及你在「豆里的录音」窗口中二次确认删除的条目。
- **不遥控物理录音键**：不会向录音豆发送开始/停止物理录音的命令，物理录音始终完全由你亲自按键控制。
- **不改默认扬声器**：只按规则管理默认麦克风，绝不篡改播放输出设备。
- **不存盘、不上云**：实时声音直接送入虚拟声卡，试听音频直接播向扬声器，不做本地留存、转写或云同步。
- **不捆绑驱动**：不附带、不代下载 VB-CABLE 安装包。

更多底层协议边界与限制见 [docs/协议与限制.md](docs/协议与限制.md)。

---

## 许可证与第三方致谢

- 本仓库源码基于 [MIT License](LICENSE) 开源；依赖库、解码器与第三方声明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
- 蓝牙协议实现参考了 MIT 许可的上游项目 [tacshi/Soundcore](https://github.com/tacshi/Soundcore)（提交 `d296a1c5c0645797ff7cd3b55e93477a99820857`）。
- 托盘与程序图标均为本项目自绘（可由 `scripts/make_icons.py` 重新生成），未使用任何官方素材。soundcore、Anker 与 VB-CABLE 商标归各自权利人所有。
- 请勿设置环境变量 `SD_ENABLE_ASIO`（检测到该变量时程序会拒绝打开声卡）。
