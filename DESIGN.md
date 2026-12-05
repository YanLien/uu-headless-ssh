# UU 连接工具设计

用户选择要访问的设备或目标，UU 负责建立连接，终端会话在这条连接上运行。Windows、Linux 使用同一套连接命令。SSH 跳转属于某个目标的路线配置。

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
    "linux-direct": { "device_id": "LINUX_UU_DEVICE_ID" },
    "build-server": {
      "via": "office",
      "ssh": { "host": "192.0.2.10", "user": "linuxuser", "port": 22 }
    }
  }
}
```

示例 ID 必须替换成真实设备 ID。直接目标使用 UU 的终端协议，终端类型由被控端决定。Linux 需要运行支持该协议的被控端。

`via` 目标引用一个直接 UU 目标。现有自动跳转适配 Windows PowerShell：SSH 由 Windows 发起，认证和可信主机密钥保留在 Windows 上。不会因本机能直连 SSH 就绕过配置的 UU 路线。循环、缺失的跳板及含命令注入字符的 SSH 参数在连接前拒绝。

原来的平面配置继续读取：在内存中映射为 `windows` 直接目标和可选的 `linux` 跳板目标，默认直接目标。不会改写用户的配置。旧 `ssh`、`terminal`、Python 入口仍保留兼容。

## 运行结构

```mermaid
flowchart LR
    U[uu connect TARGET] --> R[目标解析]
    R --> M[连接管理器]
    M --> L[需要时读取本机 UU 登录]
    M --> B[共享 Rust 后台]
    T1[本地终端客户端 1] <-->|私有 Unix socket| B
    T2[本地终端客户端 2] <-->|私有 Unix socket| B
    B <-->|UU 信令与 WebRTC 终端通道| D[远端设备]
    D --> S[远端 PowerShell / Shell]
    S -.可选 Windows SSH 跳转.-> N[下游目标]
```

`uu` 是 `uu-headless` 的短入口。启动器完成目标解析后通过 `exec` 变为 Rust 终端客户端，不增加一层 PTY。共享后台和本地终端客户端由同一个协议二进制提供不同运行模式。

登录辅助程序预编译为原生 Swift，只在设备发现或新后台启动时读取本机已有登录。凭据留在子进程环境，不通过本地终端 IPC 传递，不写第二份令牌文件。解析后的跳转参数通过继承的匿名描述符传给客户端，不创建临时路线文件。

## 连接共享与退出

同一 UU 设备的多个目标和窗口共享一个后台。每个窗口按自己的会话编号传输数据。设备锁覆盖启动竞态；账号连接锁防止连接另一设备时新建竞争信令连接。旧后台没有账号锁时，也检查其仍存活的私有 socket。

现阶段同一信令身份的跨设备并发没有安全共存保证，因此另一设备仍在使用时拒绝新建后台。官方 UU 已有远控时也拒绝启动。官方连接状态无法确认时保守停止，不修改官方 App 或服务。

- 本次新建的会话：退出、Ctrl+]、EOF 或终止信号触发清理，等待远端确认。
- 已有会话：退出附件时只发送分离；用户在远端输入 `exit` 或调用 `close` 则会结束它。
- 归属不明：保留，不根据后续偶然出现的会话猜测归属。
- 最后一个本地客户端离开：约 10 秒空闲后退出；可调用 `disconnect` 提前结束。
- 主动断开：重试已登记的待清理项，返回是否确认及待处理 ID；调用方还等待设备锁释放，确认后台已经退出。
- 网络断开：清理无法确认时报告 ID，不自动反复重入信令房间。

## 后续网络通道

用户接口继续围绕目标，连接实现可以增加 UU TCP 转发，让 SSH、SCP 等本机标准客户端使用 UU 提供的通道。上游已有端口映射实现，但它与终端连接的共享、身份冲突及 Windows 实机兼容仍需单独验证。本版没有把它包装成已完成的通用隧道或 VPN，也不暴露未经验证的 `proxy` / `forward` 命令。

控制端当前仍是 macOS。Windows、Linux 作为控制端需要各自的登录凭据来源和终端输入实现，不能仅靠改命令名称承诺支持。
