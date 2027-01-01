# 分发材料的来源和维护

应用代码沿用根目录 `LICENSE`。`ARTWORK.md` 单独说明二创插画，不将原作或插画纳入代码许可。`packaging/licenses.ts` 在桌面包组装时生成 `licenses/`。不要将此源码目录原样复制来代替生成步骤。

- `Frontend.txt`：从工作台生产依赖及必需 peer 依赖递归收集包内许可证，涵盖共用这些依赖的两个 Driver；DOMPurify 选用 Apache-2.0。KaTeX 0.18.4 的 20 个 TTF 字形文件（另有 WOFF/WOFF2）在字体 name 表中声明 OFL 1.1 和 12 个保留字体名，详见 `KaTeX-fonts.txt`。[OFL 文本来源](https://github.com/spdx/license-list-data/blob/main/text/OFL-1.1.txt)。升级时重新核对。
- `Rust.txt`：读取两个工作区及适用的 Landstrip 锁定依赖，按目标平台列出 crates.io 来源及去重的许可文本。包含部分构建和测试依赖，不代表每个条目都链接到二进制。MPL-2.0 源码以对应版本的 `.crate` 随包提供。当前依赖常规目录结构的 Cargo registry 和 cache，不支持自行重写的 vendor 源。
- Unix：`landstrip-0.22.5-source.tar.gz` 是[上游标签](https://github.com/landstrip/landstrip/tree/0.22.5)的完整源码归档，包含锁文件和构建脚本。生成器核对源码 SHA-256，从中提取 LGPL 2.1；另将适用平台的依赖源码按 Cargo.lock 校验后组成 `landstrip-crates.tar.gz`。Linux 上游二进制使用 musl。对外分发用 CI 固定的二进制；不要用相同版本号的自编译文件冒充上游发布文件。升级时一起更新二进制、源码摘要、构建脚本、组件声明和测试。
- Windows：`bin/MXC-LICENSE.md` 取自 SHA-256 固定的 Microsoft MXC SDK 1.3.0。还需单独核对 Windows SDK / WebView2 Loader 的再分发条件，Rust 绑定的 MIT 许可不覆盖 SDK。

## Rust 例外表

部分 crate 的发布归档缺少仓库根目录的许可证。下列文件用于当前锁定版本，升级后需要按 `.cargo_vcs_info.json` 复核：

- `alloc.txt`：[alloc-stdlib](https://github.com/dropbox/rust-alloc-no-stdlib/blob/0a81fd6928ea3b33c8cd484aa4575d50ffb98012/LICENSE)
- `defmt.txt`：[defmt-parser](https://github.com/knurling-rs/defmt/blob/4a8cdb44891ed57b8ff5a023b6bec7137c48708f/LICENSE-MIT)
- `dlopen.txt`：[dlopen2、dlopen2_derive](https://github.com/OpenByteDev/dlopen2/blob/cc80e4a0a90d499b677fdf7743699b4b3a43a989/LICENSE)
- `mlua.txt`：[mlua-sys](https://github.com/mlua-rs/mlua/blob/e7fa8d75bb3947648605562694d03c1ce4c82b20/LICENSE)
- `sekaio.txt`：[Sekaio 0.1.0 各子包共用的 MIT 许可证](https://github.com/youyoEulgo/sekaio/blob/38d18b1c5a756bef50eb86ad3c7c9c41ab1b9ae0/LICENSE)。仅在发布归档未附许可证时使用。
- `simd.txt`：[uuid-simd、vsimd](https://github.com/Nugine/simd/blob/d74c030d9dc4f3cae02146d1f497ff62726ef09a/LICENSE)
- `webview.txt`：[webview2-com 系列](https://github.com/wravery/webview2-rs/blob/edc2caf886175ccaebe86078c9cfe1ae2a187328/LICENSE)
- `objc.txt`：[objc2 系列](https://github.com/madsmtm/objc2/blob/d7d2fa23ceaa5e6096c923b081040e5d81b3b9df/LICENSE.md)。上游仅指向 MIT 条款，另按 Cargo 作者字段列出参与者并附通用 MIT 条款。
- `appindicator.txt`：libappindicator-sys 采用同一提交的 libappindicator 0.10.0 的 LICENSE-MIT。
- `MPL-2.0.txt`：selectors 使用 cssparser 0.38.0 随附的标准 MPL 2.0 文本。

这些检查验证材料是否存在，不代替对嵌入的第三方代码、素材权利及分发渠道的人工核对。
