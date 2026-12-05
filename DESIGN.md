# UU 连接工具设计

设计目标是让任意具备控制端能力的设备，通过 UU 连接另一台具备被控能力的设备。macOS、Windows、Linux 都可以承担控制端或被控端角色，角色由当次连接决定。用户选择目标，UU 建立对应的连接，远端提供自己的终端能力。

当前实现范围：本项目控制端已实现 macOS 和 Linux；Windows 控制端尚未实现。Mac → Windows、Mac → Linux 是目标组合的两个例子，不是架构对控制端的永久限制。Linux 直接目标使用它自己的 UU 设备 ID，不经过另一台 Windows。

## 三个对象

| 对象 | 表示什么 | 生命周期 |
| --- | --- | --- |
| 目标 Target | 用户希望到达哪里，使用哪个 UU 设备、是否需要跳板 | 本地配置 |
| 连接 Connection | 当前账号到 UU 设备的一条后台连接 | 按需启动、共享、空闲退出或主动断开 |
| 会话 Session | 远端 PowerShell / Shell 的一次终端会话 | 创建、接入、分离、结束 |

UU 设备 ID 来自账号设备列表。它不同于终端的 `session_id`，也不同于 SSH 地址。设备名称只是显示信息；稳定的目标别名由本地配置保存，不依赖名称模糊匹配。

## 公共接口

```text
uu devices [--json]
uu targets [--json]
uu connect [TARGET]
uu sessions [TARGET] [--json]
uu attach TARGET SESSION
uu close TARGET SESSION...
uu disconnect [TARGET]
uu check [TARGET]
```

- `devices` 只读查询账号设备及在线状态，不加入信令房间、不启动终端。输出仅含显式允许的身份、名称和状态字段。
- `targets` 只读本地配置，显示目标、默认项和路线。
- `connect` 接入目标终端；远端决定是 PowerShell、bash、zsh 等。
- `sessions` 建立或复用 UU 连接并查询会话，不额外创建远端 Shell。
- `attach` 接入已有会话；退出只分离，保留原有任务。
- `close` 明确结束指定会话及其中的程序。它只处理传入的会话 ID。
- `disconnect` 只关闭已有的空闲共享连接。有客户端使用或正在握手、清理时拒绝执行。后台不存在时直接返回，不为了断开而启动连接。
- `check` 输出 JSON。直接目标检查终端服务与会话查询能力，不创建 Shell；经 Windows 的 SSH 目标检查 Linux 身份并清理其测试会话。JSON 的 `kind` 分别为 `terminal-service` 和 `ssh-identity`。

无参数显示帮助，不自动打开某台 Linux 的 SSH。`uu connect` 省略目标时使用配置中的默认项。显式 UU ID 可在未配置别名时直接使用。所有命令支持指定 `--config PATH`；`UU_HEADLESS_CONFIG` 可以设置配置位置。

## 目标与路线

配置版本 2：

```json
{
  "version": 2,
  "default": "office",
  "targets": {
    "office": { "device_id": "UU_DEVICE_ID" },
    "linux": { "device_id": "LINUX_UU_DEVICE_ID" },
    "build-server": {
      "via": "office",
      "ssh": { "host": "192.0.2.10", "user": "linuxuser", "port": 22 }
    }
  }
}
```

示例 ID 必须替换成真实设备 ID。直接目标使用 UU 的终端协议，终端类型由被控端决定。Linux 需要运行支持该协议的被控端。

`via` 目标引用一个直接 UU 目标。现有自动跳转适配 Windows PowerShell：SSH 由 Windows 发起，认证和可信主机密钥保留在 Windows 上。不会因本机能直连 SSH 就绕过配置的 UU 路线。循环、缺失的跳板及含命令注入字符的 SSH 参数在连接前拒绝。

原来的平面配置继续读取：在内存中映射为 `windows` 直接目标和可选的 `linux-via-windows` 兼容跳板目标，默认直接目标。不会改写用户的配置。旧 `ssh`、`terminal`、Python 入口仍保留兼容。没有 Linux 自己的 UU 设备 ID 时，`uu connect linux` 不会隐式退回 Windows SSH。

## 运行结构

```mermaid
flowchart LR
    A[设备 A：控制端] --> P[本机平台适配]
    P --> U[UU 连接与会话核心]
    U <-->|UU 协议| B[设备 B：被控端]
    B --> T[设备 B 的终端能力]
```

A、B 可以分别是 macOS、Windows 或 Linux；是否可用取决于两端是否实现对应能力。当前连接管理保护仍会阻止未经验证的跨设备并发。旧 SSH 跳板作为明确命名的兼容路线单独保留。

`uu` 是 `uu-headless` 的短入口。启动器完成目标解析后通过 `exec` 变为 Rust 终端客户端，不增加一层 PTY。共享后台和本地终端客户端由同一个协议二进制提供不同运行模式。

登录来源由 `src/platform.rs` 选择：macOS 默认调用预编译 Swift 辅助程序，在内存中读取官方 App 登录并传给子进程；Linux 读取本机现有兼容客户端的私有登录文件，清除可覆盖账号的继承环境变量。`UU_HEADLESS_AUTH_CONFIG` 可以显式选择私有登录文件，文件校验失败时不会启动网络进程。两种方式均不通过本地终端 IPC 传递凭据，不写第二份令牌文件。Linux 的首次登录流程尚未包装进公共命令。

解析后的跳转参数通过继承的匿名描述符传给客户端，不创建临时路线文件。macOS 的运行目录保持 `/private/tmp/uu-headless-UID`，Linux 使用 `/tmp/uu-headless-UID`，目录、锁和 socket 均检查当前用户及私有权限。

## 连接共享与退出

同一 UU 设备的多个目标和窗口共享一个后台。每个窗口按自己的会话编号传输数据。设备锁覆盖启动竞态；本机身份连接锁防止连接另一设备时复用相同身份新建竞争信令连接。旧后台没有账号锁时，也检查其仍存活的私有 socket。

现阶段同一信令身份的跨设备并发没有安全共存保证，因此另一设备仍在使用时拒绝新建后台。macOS 查询官方 UU 连接状态，已有远控或无法确认状态时保守停止；Linux 通过 `/proc` 仅读取进程名与所有者，同用户的其他原生 UU 主机或控制端仍在运行时拒绝另启后台。后者是保守的进程检测，不等同于查询远控活跃状态。既有共享后台在检查前复用，不修改其他 App 或服务。

- 本次新建的会话：退出、Ctrl+]、EOF 或终止信号触发清理，等待远端确认。
- 已有会话：退出附件时只发送分离；用户在远端输入 `exit` 或调用 `close` 则会结束它。
- 归属不明：保留，不根据后续偶然出现的会话猜测归属。
- 最后一个本地客户端离开：约 10 秒空闲后退出；可调用 `disconnect` 提前结束。
- 主动断开：重试已登记的待清理项，返回是否确认及待处理 ID；调用方还等待设备锁释放，确认后台已经退出。
- 网络断开：清理无法确认时报告 ID，不自动反复重入信令房间。

## 后续网络通道

用户接口继续围绕目标，连接实现可以增加 UU TCP 转发，让 SSH、SCP 等本机标准客户端使用 UU 提供的通道。上游已有端口映射实现，但它与终端连接的共享、身份冲突及 Windows 实机兼容仍需单独验证。本版没有把它包装成已完成的通用隧道或 VPN，也不暴露未经验证的 `proxy` / `forward` 命令。

## 平台适配边界

公共命令和目标模型不按操作系统分叉。连接核心负责设备发现、UU 信令、数据通道、会话编号和清理；平台适配负责本机差异。

| 边界 | 职责 | 当前情况 |
| --- | --- | --- |
| 登录与本机身份 | 获取账号凭据、本机身份、其他客户端状态 | macOS 复用官方登录；Linux 读取现有私有配置；Windows 待适配 |
| 本地终端 | 输入输出、原始模式、窗口大小、退出信号 | macOS / Linux 共用 POSIX TTY；Windows 控制台待适配 |
| 本地进程与 IPC | 后台生命周期、锁、前台客户端通信 | macOS / Linux 使用 Unix socket 与文件锁；Windows 待适配 |
| UU 协议与目标模型 | 设备 ID、连接、终端帧、会话与所有权 | 面向协议能力，不把远端写死为 PowerShell 或 Linux Shell |
| 被控端能力 | 接收 UU 终端协议并提供本机 Shell | 由对应官方或兼容被控端提供 |

Linux 文本模式通过 `headless-tools` 特性构建，跳过桌面捕获、输入注入、GTK 和显示服务的 C 引擎。构建器支持本机 macOS / Linux，以及独立目录下的 Linux 交叉构建，不覆盖本机安装。Linux CI 使用真实内核的 Unix socket / PTY、合成登录和模拟 UU 服务，远端实机链路仍需另外验证。

后续增加 Windows 控制端时，需实现并验证其登录、控制台、IPC 和构建适配，再沿用同一组公共命令。当前不是所有平台已可运行的成品。
