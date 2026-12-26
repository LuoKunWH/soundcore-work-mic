# 第三方声明

## 协议参考

蓝牙诊断协议的帧结构、握手与音频布局参照 MIT 许可的上游项目，并在本仓库中以 Rust 独立实现：

- **项目**：[tacshi/Soundcore](https://github.com/tacshi/Soundcore)
- **提交**：`d296a1c5c0645797ff7cd3b55e93477a99820857`
- **版权**：Copyright (c) 2026 Rocky Shi
- **许可**：MIT（全文见 [third_party/licenses/tacshi-Soundcore-MIT-d296a1c.txt](third_party/licenses/tacshi-Soundcore-MIT-d296a1c.txt)）

录音列表（`1B/0E`）与删除（`1A/10`）的帧格式参照 [imraywang/openbean](https://github.com/imraywang/openbean)（Apache-2.0，提交 `6f56b89`）的 `docs/PROTOCOL.md` 第 7、12a 节，在本仓库中独立实现，未收录其代码。

`ozil56/SoundcoreForWindows` 在 `3ea51c739a937f144be9c62a4a0b7e103ba3df03` 无仓库级许可证，本仓库未收录或改写其代码。

## 原生解码器与依赖库

- **libopus**：静态链接 Xiph.org Foundation 的 libopus（BSD-3-Clause 许可），仅用于实时与试听 Opus 帧解码（`opus_decoder_create` / `opus_decode` / `opus_decoder_destroy`）。
- **Rust 依赖**：完整依赖与版本锁定在 [Cargo.toml](Cargo.toml) 与 [Cargo.lock](Cargo.lock) 中（均为 MIT / Apache-2.0 等开源许可，包括 `windows`、`tokio`、`p256`、`aes`、`hkdf`、`sha2`、`serde_json`、`thiserror`、`async-trait`）。
- **VB-CABLE**：本仓库不附带 VB-CABLE 驱动安装包。VB-CABLE 为 VB-Audio 的 Donationware 产品，请自行从官方页面下载安装。

> 注：早期 Python 版本（`v0.3.4`）及其离线 wheel 依赖清单保留在 Git 历史标签 `v0.3.4` 中。
