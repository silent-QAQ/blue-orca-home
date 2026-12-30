# 第三方依赖与素材声明

## Android 首页 Live2D

- [SakuraMotion/PurismCore v1.1.0](https://github.com/SakuraMotion/PurismCore/releases/tag/v1.1.0)，MIT，Copyright (c) 2026 Sakura Motion Project。使用发布附件 `PurismCoreBundle-v1.1.0.h`（SHA-256 `56387c85c5978da63e364492bb50ecd4220f9998e27a376691d15c1de51c3913`），许可随 APK 打包在 `assets/live2d/PurismCore-LICENSE.txt`。这是兼容运行时，不含 Cubism SDK。
- 大肥鱼：用户提供的 `大肥鱼live2d/`，随附说明署名狐宫静。APK 包含 `.moc3`、原始待机动作、等比缩小至最长边 2048 的三张纹理及静态预览图。素材独立于工程源码许可，公开分发前需确认作者的授权范围。
- 模型与显示层分离的设计参考 [live2d-widget](https://github.com/stevenjoezhang/live2d-widget)，未引入其网页脚本或其他角色素材。

## Android 语音输入

本地：Alpha Cephei 的 `com.alphacephei:vosk-android:0.3.75`（Maven Central）及 [vosk-model-small-cn-0.22](https://alphacephei.com/vosk/models)（Apache-2.0）。原始 ZIP SHA-256 `3af8b0e7e0f835ae9d414ce5df580237a3cfb08d586c9fbbb0f7ff29ad5b14ba`，许可随 APK 放在 `assets/speech/LICENSE-APACHE.txt`。

在线：参考用户提供的 `nanowhisper-main`（jicaiinc/NanoWhisper，Apache-2.0）录音流程及 OpenAI 兼容转写协议，使用 Android AudioRecord 和宿主 Rust 媒体层实现，不包含桌面运行时或密钥。multipart 新增依赖为 mime_guess 2.0.5（MIT）和 unicase 2.9.0（MIT OR Apache-2.0）。

生成依据：`Cargo.lock`（version 4）与 crates.io 各包 `Cargo.toml` 的 `license` 字段；锁定依赖共 342 个 crates.io 包，全部有明确许可，无 AGPL、SSPL 或 GPL 强制传染许可。
发行前请以 `cargo-deny`/`cargo-about` 对实际发行包再次核对，并保留各依赖原始版权与许可文件。

## Rust / crates.io（按许可分组）

### (Apache-2.0 OR MIT) AND BSD-3-Clause（1）

encoding_rs 0.8.44

### (MIT OR Apache-2.0) AND Unicode-3.0（1）

unicode-ident 1.0.27

### 0BSD OR MIT OR Apache-2.0（1）

adler2 2.0.1

### Apache-2.0（1）

sync_wrapper 1.0.3

### Apache-2.0 AND ISC（1）

ring 0.17.14

### Apache-2.0 OR BSL-1.0（1）

ryu 1.0.23

### Apache-2.0 OR ISC OR MIT（2）

hyper-rustls 0.27.11、rustls 0.23.49

### Apache-2.0 OR MIT（18）

aes-gcm 0.10.3、atomic-waker 1.1.2、autocfg 1.5.2、base64ct 1.8.3、equivalent 1.0.3、fastrand 2.5.0、ghash 0.5.1、idna_adapter 1.2.2、indexmap 2.15.0、multiversion_no_op 1.0.0、pin-project-lite 0.2.19、polyval 0.6.2、rustc-hash 2.1.5、utf8_iter 1.1.0、utf8parse 0.2.2、utf_types 1.0.0、uuid 1.29.3、zeroize 1.9.2

### Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT（10）

linux-raw-sys 0.12.1、rustix 1.1.6、wasi 0.11.1+wasi-snapshot-preview1、wasip2 1.0.4+wasi-0.2.12、wasm-encoder 0.224.1、wasmparser 0.221.3、wasmparser 0.224.1、wast 224.0.1、wat 1.224.0、wit-bindgen 0.57.1

### Apache-2.0/MIT（1）

fxhash 0.2.1

### BSD-2-Clause OR Apache-2.0 OR MIT（2）

zerocopy 0.8.66、zerocopy-derive 0.8.66

### BSD-3-Clause（1）

subtle 2.6.1

### BSD-3-Clause OR Apache-2.0（2）

moxcms 0.8.2、pxfm 0.2.2

### CDLA-Permissive-2.0（2）

webpki-roots 0.26.11、webpki-roots 1.0.12

### ISC（4）

ego-tree 0.10.0、rustls-webpki 0.103.17、scraper 0.24.0、untrusted 0.9.0

### MIT（52）

axum 0.8.9、axum-core 0.5.6、bytes 1.12.2、cargo_metadata 0.19.2、cfg_aliases 0.2.2、data-encoding 2.11.1、derive_more 2.1.1、derive_more-impl 2.1.1、generic-array 0.14.7、goblin 0.8.2、http-body 1.1.0、http-body-util 0.1.5、hyper 1.13.1、hyper-util 0.1.22、libm 0.2.16、libsqlite3-sys 0.35.0、mio 1.2.6、new_debug_unreachable 1.0.6、nom 7.1.3、phf 0.11.3、phf_codegen 0.11.3、phf_generator 0.11.3、phf_macros 0.11.3、phf_shared 0.11.3、precomputed-hash 0.1.1、redox_syscall 0.5.18、rusqlite 0.37.0、scroll 0.12.0、scroll_derive 0.12.1、simd-adler32 0.3.10、slab 0.4.12、smawk 0.3.3、spin 0.9.9、strsim 0.11.1、synstructure 0.14.0、textwrap 0.16.4、tokio 1.54.2、tokio-macros 2.7.2、tokio-stream 0.1.19、tokio-tungstenite 0.29.0、tokio-util 0.7.20、tower 0.5.3、tower-http 0.6.11、tower-layer 0.3.3、tower-service 0.3.3、tracing 0.1.45、tracing-core 0.1.37、try-lock 0.2.5、want 0.3.2、weedle2 5.0.0、winnow 0.7.15、zmij 1.0.23

### MIT / Apache-2.0（1）

futf 0.1.5

### MIT AND BSD-3-Clause（1）

matchit 0.8.4

### MIT OR Apache-2.0（173）

aead 0.5.2、aes 0.8.4、anstream 1.0.1、anstyle 1.0.15、anstyle-parse 1.0.1、anstyle-query 1.1.6、anstyle-wincon 3.0.12、anyhow 1.0.105、argon2 0.5.3、arrayvec 0.7.9、askama 0.13.1、askama_derive 0.13.1、askama_parser 0.13.0、base64 0.22.1、base64 0.23.1、basic-toml 0.1.10、bitflags 2.13.2、blake2 0.10.6、block-buffer 0.10.4、bumpalo 3.20.4、camino 1.2.6、cargo-platform 0.1.9、cc 1.14.0、cfg-if 1.0.5、chacha20 0.10.2、cipher 0.4.4、clap 4.6.10、clap_builder 4.6.10、clap_derive 4.6.9、clap_lex 1.1.2、colorchoice 1.0.6、cpufeatures 0.2.17、cpufeatures 0.3.2、crc32fast 1.5.6、crypto-common 0.1.7、ctr 0.9.2、deranged 0.5.9、digest 0.10.7、displaydoc 0.2.7、dtoa 1.0.11、errno 0.3.15、fdeflate 0.3.7、find-msvc-tools 0.1.18、flate2 1.1.11、form_urlencoded 1.2.3、futures-channel 0.3.34、futures-core 0.3.34、futures-io 0.3.34、futures-macro 0.3.34、futures-sink 0.3.34、futures-task 0.3.34、futures-util 0.3.34、getrandom 0.2.17、getrandom 0.3.4、getrandom 0.4.4、glob 0.3.4、hashbrown 0.15.5、hashbrown 0.17.2、hashlink 0.10.0、heck 0.5.0、html5ever 0.35.0、http 1.6.0、httparse 1.10.1、httpdate 1.0.4、idna 1.1.0、image 0.25.10、image-webp 0.2.5、inout 0.1.4、ipnet 2.12.3、is_terminal_polyfill 1.70.2、itoa 1.0.19、js-sys 0.3.107、leb128 0.2.7、libc 0.2.191、lock_api 0.4.14、log 0.4.35、markup5ever 0.35.0、match_token 0.35.0、mime 0.3.18、num-conv 0.2.2、num-traits 0.2.19、once_cell 1.21.4、once_cell_polyfill 1.70.2、opaque-debug 0.3.1、parking_lot 0.12.5、parking_lot_core 0.9.12、password-hash 0.5.0、percent-encoding 2.3.2、pkg-config 0.3.34、png 0.18.1、powerfmt 0.2.1、ppv-lite86 0.2.21、proc-macro2 1.0.107、quinn 0.11.12、quinn-proto 0.11.19、quinn-udp 0.5.16、quote 1.0.47、rand 0.10.5、rand 0.8.8、rand 0.9.5、rand_chacha 0.9.0、rand_core 0.10.1、rand_core 0.6.4、rand_core 0.9.5、rand_pcg 0.10.3、reqwest 0.12.28、roxmltree 0.20.0、rustc_version 0.4.1、rustls-pki-types 1.16.0、rustversion 1.0.23、scopeguard 1.2.0、semver 1.0.28、serde 1.0.230、serde_core 1.0.230、serde_derive 1.0.230、serde_json 1.0.157、serde_path_to_error 0.1.20、serde_spanned 0.6.9、servo_arc 0.4.3、sha1 0.10.7、sha2 0.10.9、shlex 2.0.1、signal-hook-registry 1.4.9、simdutf8 0.1.5、siphasher 1.0.5、smallvec 1.16.6、socket2 0.6.7、stable_deref_trait 1.2.1、static_assertions 1.1.0、string_cache 0.8.9、string_cache_codegen 0.5.4、syn 2.0.119、syn 3.0.10、tempfile 3.27.0、thiserror 2.0.21、thiserror-impl 2.0.21、time 0.3.55、time-core 0.1.9、time-macros 0.2.32、tokio-rustls 0.26.6、toml 0.8.23、toml_datetime 0.6.11、toml_edit 0.22.27、toml_write 0.1.2、tungstenite 0.29.0、typenum 1.20.1、unicode-width 0.2.3、universal-hash 0.5.1、url 2.5.9、utf-8 0.7.6、wasm-bindgen 0.2.130、wasm-bindgen-futures 0.4.80、wasm-bindgen-macro 0.2.130、wasm-bindgen-macro-support 0.2.130、wasm-bindgen-shared 0.2.130、wasm-streams 0.4.2、web-sys 0.3.107、web-time 1.1.0、web_atoms 0.1.3、windows-link 0.101.0、windows-link 0.2.1、windows-sys 0.101.0、windows-sys 0.52.0、windows-sys 0.61.2、windows-targets 0.52.6、windows_aarch64_gnullvm 0.52.6、windows_aarch64_msvc 0.52.6、windows_i686_gnu 0.52.6、windows_i686_gnullvm 0.52.6、windows_i686_msvc 0.52.6、windows_x86_64_gnu 0.52.6、windows_x86_64_gnullvm 0.52.6、windows_x86_64_msvc 0.52.6

### MIT OR Apache-2.0 OR LGPL-2.1-or-later（2）

r-efi 5.3.0、r-efi 7.2.0

### MIT OR Apache-2.0 OR Zlib（3）

lru-slab 0.1.3、zune-core 0.5.5、zune-jpeg 0.5.17

### MIT OR Zlib OR Apache-2.0（2）

miniz_oxide 0.8.9、miniz_oxide 0.9.1

### MIT/Apache-2.0（21）

core_detect 1.0.0、downcast-rs 1.2.1、fallible-iterator 0.3.0、fallible-streaming-iterator 0.1.9、fs-err 2.11.0、mac 0.1.1、minimal-lexical 0.2.1、multi-stash 0.2.0、plain 0.2.3、quick-error 2.0.1、serde_urlencoded 0.7.1、siphasher 0.3.11、string-interner 0.18.0、tendril 0.4.3、toml 0.5.11、vcpkg 0.2.15、version_check 0.9.5、wasmi 0.40.0、wasmi_collections 0.40.0、wasmi_core 0.40.0、wasmi_ir 0.40.0

### MPL-2.0（12）

cssparser 0.35.0、cssparser-macros 0.6.1、dtoa-short 0.3.5、selectors 0.31.0、uniffi 0.29.4、uniffi_bindgen 0.29.4、uniffi_core 0.29.4、uniffi_internal_macros 0.29.4、uniffi_macros 0.29.4、uniffi_meta 0.29.4、uniffi_pipeline 0.29.4、uniffi_udl 0.29.4

### Unicode-3.0（18）

icu_collections 2.4.0、icu_locale_core 2.4.0、icu_normalizer 2.4.0、icu_normalizer_data 2.4.0、icu_properties 2.4.0、icu_properties_data 2.4.0、icu_provider 2.4.0、litemap 0.8.3、potential_utf 0.1.6、tinystr 0.8.5、writeable 0.6.4、yoke 0.8.4、yoke-derive 0.8.4、zerofrom 0.1.8、zerofrom-derive 0.1.8、zerotrie 0.2.5、zerovec 0.11.9、zerovec-derive 0.11.7

### Unlicense OR MIT（6）

byteorder 1.5.1、byteorder-lite 0.1.0、jiff 0.2.46、jiff-core 0.1.8、jiff-tzdb 0.1.10、memchr 2.8.4

### Zlib（2）

foldhash 0.1.5、zlib-rs 0.6.10

### Zlib OR Apache-2.0 OR MIT（2）

bytemuck 1.25.2、tinyvec 1.13.3

GIF 解码依赖（crates.io）：gif 0.14.2、weezl 0.1.12（MIT OR Apache-2.0），color_quant 1.1.0（MIT）。

## Android / Maven

- `androidx.activity:activity-compose:1.10.1` — Apache-2.0（Google Maven）
- `androidx.webkit:webkit:1.12.1` — Apache-2.0（Google Maven），用于按需配置系统 WebView 的代理，未捆绑浏览器内核。
- `androidx.compose:compose-bom:2025.05.01` 及 `foundation`、`material3` — Apache-2.0（Google Maven）
- `net.java.dev.jna:jna:5.18.1`（aar/jar）— Apache-2.0 OR LGPL-2.1-or-later（Maven Central）；本项目按 Apache-2.0 使用
- `termux-app-master/terminal-emulator` — Apache-2.0（Termux 主仓库 LICENSE.md 明确列出的 Apache 2.0 例外；包含终端模拟器与 JNI PTY）
- `termux-app-master/terminal-view` — Apache-2.0（Termux 主仓库 LICENSE.md 明确列出的 Apache 2.0 例外）

Termux 终端库由 `android/settings.gradle.kts` 从工作区相邻的 `../termux-app-master` 本地源码构建。Termux 主应用其余代码为 GPLv3-only，本项目没有依赖该应用模块；`termux-shared` 中的 `com.termux.shared.termux/*` 也为 GPLv3-only，未纳入构建。
- `junit:junit:4.13.2` — EPL-1.0（Maven Central，仅测试依赖，不进入发行包）
- `org.json:json:20230618` — Public Domain（按其 POM 标注，仅供 JVM 单测；设备使用 Android 自带的 `org.json`）。

本地 Termux 修改：两个库的 Gradle 默认混淆配置适配主工程；`TerminalSession` 改用 Android `ParcelFileDescriptor` 持有 PTY，避免反射访问私有字段与对未启动的进程执行关闭操作。

SnowLuma 2.4.2：本地 `SnowLuma-main` 的 Core 增加原生管理模式；Android 通过本机管理 API 通信。构建 6 不包含 SnowLuma 运行时、React 前端、Linux 系统镜像或 QQ 安装包。

## 构建与校验工具（不随产物分发）

- Python 3.11+ 标准库 — PSF-2.0（`tools/*.py`）
- GitHub Actions：`actions/checkout`、`actions/setup-python`、`actions/setup-java` — MIT
- Rust 工具链、Android SDK/NDK、cargo-ndk、cargo-deny — 各自许可，由构建环境单独提供

## 素材与文案

- `android/app/src/main/res/drawable/orca.xml`：本项目自绘矢量图标，随项目双许可提供。
- 其余界面文案、图标与内嵌网页资源为本项目新写，不含旧项目专有文案或品牌资源。

## MPL-2.0 组件说明

MPL-2.0 为文件级弱著佐权许可，上述 `MPL-2.0` 分组组件（UniFFI、cssparser、selectors 等）按各自版本
在 crates.io 公开源码（https://crates.io/crates/<名称>/<版本>），许可全文见 https://mozilla.org/MPL/2.0/ 。
对这些组件源文件所做的修改（如有）须按 MPL-2.0 提供；本项目自有代码不受 MPL-2.0 传染。

## Android 本地陪伴与语音

- [OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models) 的 YuNet `face_detection_yunet_2026may.onnx`（MIT，Copyright 2020 Shiqi Yu）与 Progressive Teacher / MobileFaceNet `facial_expression_recognition_mobilefacenet_2022july.onnx`（Apache-2.0，Copyright 2022 Shenzhen Institute of Artificial Intelligence and Robotics for Society），原始权重分别保存为 `assets/companion/yunet.onnx` 和 `fer.onnx`。许可随包置于同目录。五点对齐参考上游 `facial_fer_model.py`，Android 端使用 Kotlin 实现。
- [ONNX Runtime Android 1.22.0](https://github.com/microsoft/onnxruntime/tree/v1.22.0)，MIT，Copyright Microsoft Corporation。仅使用 CPU 本地推理，许可见 `assets/companion/ORT-LICENSE.txt`。
- `assets/live2d/voice` 中的 50 条中文动作语音使用 [Qwen3-TTS-12Hz-1.7B-Base](https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base)（Apache-2.0）本地合成，输出 24 kHz 单声道 16 位 PCM。声线参考来自 [肥鱼语音项目](https://huggingface.co/Esmerubphire/FeiyuVoice-CosyVoice3)发布的可爱和温柔合成参考语音；原始声源署名为星落落_oi，适用范围见该项目的 [素材来源及授权说明](https://github.com/Esmerubphire/astrbot_plugin_feiyu_voice/blob/main/COPYRIGHT.md)。应用仅包含本次合成的动作语音，不包含模型或参考语音。
