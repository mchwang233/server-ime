# Server IME 0.1.18-rust.6 迁移验收

2026-12-27，Rocky Linux 9.8 x86_64，Rust 1.85.1 release 构建，Xvnc 1024×768、独立 D-Bus 与托管 IBus。测试只使用临时用户目录。运行时为 Rust 监管进程和 Rust 输入服务，服务内绘制 GTK 3 面板并调用 libime、libpinyin 和原有的 C++ 接口库。旧 Python 产品及测试客户端只在对照或验收时使用。

## 桌面按键延迟

计时在发布打包前完成，之后只更新了路径映射、许可材料和离线源码打包。两组独立的配对实验。每组在两个桌面会话中逐轮交替运行 AB、BA，各预热一轮，再各测 24 轮。每轮连续输入 nihao、zhongguoshurufa、woyongdockerbushu 共 37 次字母键。每个版本每组 888 个样本。计时范围为客户端同步调用 IBus process_key_event 至拿到返回值。每段输入后另行确认面板收到相同版本的候选，确认操作和清空按键均在计时区间外。

| 对照版本 | 中位数，毫秒 | 原生版中位数 | 降幅 | P95，毫秒 | 原生版 P95 | 降幅 | 原生版中位数更低的轮数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Python 0.1.17 | 12.8278 | 6.8715 | 46.4% | 17.3581 | 10.5352 | 39.3% | 24/24 |
| Python + Rust 0.1.18-rust.5 | 7.5238 | 6.7781 | 9.9% | 11.0743 | 10.6774 | 3.6% | 24/24 |

与 Python 0.1.17 配对时，各输入串的单键中位数如下。

| 输入 | 每版样本 | Python，毫秒 | Rust，毫秒 |
| --- | ---: | ---: | ---: |
| nihao | 120 | 12.417 | 6.261 |
| zhongguoshurufa | 360 | 12.758 | 6.844 |
| woyongdockerbushu | 408 | 12.954 | 7.116 |

两组原生版的时间随机器负载而有波动。完整迁移还包括减少进程间通信、候选处理和复用混输中的拼音片段。总收益包含这些改动，单靠换语言的贡献没有单独测量。数据不涵盖键盘硬件、实际屏幕呈现、VNC 传输或远程客户端延迟。Wayland、EL7 和 EL8 未做本轮验证。

## 候选与兼容性

使用 lexicon/corpus/eval/cases-v1.jsonl 中 200 条输入，逐条对比旧版 PlatformSession.convert 与安装版 JSON Lines 的 set_composition。两端均保持长会话，关闭学习，无个人词库。纠错分别开、关各测一遍。

| 纠错 | 首选命中目标 | 前五命中目标 | 与 0.1.17 前五顺序一致 | 与 rust.5 前五顺序一致 |
| --- | ---: | ---: | ---: | ---: |
| 关闭，桌面默认 | 155/200 | 172/200 | 200/200 | 200/200 |
| 开启 | 169/200 | 183/200 | 200/200 | 200/200 |

一致性指两版输出的候选文字和顺序相同。命中率另按语料中的预期文字计分。此前独立启动模型的试测出现过少量次序波动，本表记录最终安装版的实际结果。词库维护命令 lexicon eval 使用旧版纯拼音口径，5 条含其他字符的输入会记作格式错误，本表使用支持混输的产品接口。

## 安装与运行检查

- 两个归档的 SHA-256 及安装目录 125 个文件的摘要均已校验。安装载荷中没有 Python 脚本或字节码。安装版在 PATH 指向不存在的目录时可独立解码并完成全部 5 条 JSON Lines 示例，成功提交“我爱北京天安门”。桌面测试还检查了两个产品进程的可执行文件路径和内存映射，均未加载 libpython。
- 工作树和解压后的源码包各通过 28 项 Rust 测试。后者使用全新的 Cargo 目录和离线模式，重建的发布版能解码“你好”。将 Rust 依赖目录统一为带版本号的名称并映射本地构建路径后，使用同一工具链离线重建的可执行文件与安装包内程序逐字节相同。
- 通过启动、拒绝重复启动、在线设置、拒绝无效配置、个人词库重载、学习开关、设置窗口、服务意外退出后恢复、配置保留和正常停止检查。按键测试还验证了翻页、失效候选拒绝、数字和面板选词、中英文切换、密码框直通和清屏。
- 临时词库通过备份、导出、试导入、正式导入、校验及原生表探测。369 条基础词加 1 条测试词生成 370 条，测试词作为首选。旧表以私有快照读取，隐私上下文切换到公共模型。
- 隔离 Xvnc 会话中可选的系统 IBus portal 未连接，测试走私有 IBus 地址。libpinyin 在空用户目录时可能向标准错误流写入“open  failed.”。示例标准输出均可逐行解析。

## 复现

在仓库根目录使用有 Xvnc、IBus、GTK、Python 3 与 PyGObject 的测试环境。将 native 设为已安装原生版的 current 目录，两个对照目录需要相应的旧版载荷。工具为每次桌面测试创建临时桌面和用户目录。

~~~sh
./rust/build.sh --test
./rust/build.sh --package
native="$HOME/.local/opt/server-ime-rust/current"
python3 -B integration/tools/check_native.py "$native/bin/server-ime"
for old in delivery/build/0.1.17/payload delivery/build/rust-preview5/work/payload; do
    python3 -B integration/tools/compare_desktop.py "$old" "$native" --rounds 24
    python3 -B integration/tools/compare_native.py --payload "$old" \
        --native "$native/bin/server-ime" --correction both
done
~~~

本次原始记录位于工作树 delivery/build/rust-preview6 目录。desktop-original.json 和 desktop.json 含各轮逐键样本，accuracy-original.json 和 accuracy-final.json 含候选比对结果。lifecycle.log、offline-tests.log 与 offline-build.log 分别记录服务测试、离线单测和重建。
