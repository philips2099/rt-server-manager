# RT Server Manager

RT Server Manager 是一款面向 Windows 10 / Windows 11 x64 的本地 PHP +
Nginx 环境管理工具，使用 Rust 开发，采用 Win32 原生桌面界面。

## 项目目标

通过一个绿色便携式 `rt.exe` 管理：

-   多版本 PHP。
-   多版本 Nginx。
-   多个本地网站。
-   PHP FastCGI 实例。
-   Nginx 虚拟主机。
-   服务启动、停止、重启和状态检测。
-   日志、环境诊断和配置备份。
-   Windows 系统托盘。

## 技术路线

-   Rust stable。
-   Win32 API。
-   GDI 或 Direct2D / DirectWrite。
-   Windows Shell API。
-   JSON 配置。
-   Rust 线程与消息通道。

主界面不使用 HTML、CSS、JavaScript、WebView、Electron、Node.js 或 egui。

## 重要设计约定

-   支持多个 PHP 版本，并允许网站分别绑定 PHP 版本。
-   支持多个 Nginx 版本，可设置默认版本。
-   RT 同一时间只运行一个由 RT 管理的 Nginx 实例。
-   多个网站通过 Nginx 虚拟主机共享监听端口。
-   PHP FastCGI 默认只监听 `127.0.0.1`。
-   默认只停止 RT 自己启动且身份已验证的进程。
-   删除版本登记不删除磁盘上的 PHP/Nginx 文件。
-   删除网站登记不删除网站根目录内容。
-   HTTPS 在 1.0 只预留扩展，不实现证书管理或 ACME。

## 项目文档

  文件                   用途
  ---------------------- ----------------------------------------------
  `RT_PROJECT_SPEC.md`   完整产品需求、技术架构、功能范围和验收标准
  `AGENTS.md`            TRAE、Codex 等 AI 编程助手必须遵守的开发规则
  `README.md`            项目简介、关键约定和开发入口

## 开发环境

建议准备：

1.  Windows 10 / Windows 11 x64。
2.  Rust stable 工具链。
3.  Cargo。
4.  Visual Studio Code 或 TRAE。
5.  Windows SDK（若所选 Win32 / Direct2D 绑定或构建方式需要）。

Rust 环境安装与验证以官方 Rust 安装说明为准。

## 构建命令

项目初始化后，在项目根目录执行：

``` powershell
cargo check
cargo test
cargo build
cargo build --release
```

如果需要指定 Windows MSVC 目标，先确认已安装对应的 Visual Studio C++
Build Tools 和 Windows SDK，再执行：

``` powershell
rustup target add x86_64-pc-windows-msvc
cargo check --target x86_64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
```

实际构建命令应以项目 `Cargo.toml`、`.cargo/config.toml`
和当前工具链配置为准。

## 发布与绿色版使用

发布产物是单个 `target\release\rt.exe`，携带全部 Rust 依赖（静态链接 MSVC 运行库以外的系统 DLL）。

首次使用步骤：

1. 新建一个目录（例如 `D:\RT`），把 `rt.exe` 放进去。
2. 按 `nginx\nginx-1.24.0`、`php\php8.2.37nts` 的形式放入 PHP / Nginx 目录（可放多个版本）。
3. 双击运行，RT 会在同目录自动创建 `config\` 与 `logs\`，并自动扫描 `nginx\*`、`php\*`
   登记可用版本；默认版本失效时自动指向最后登记的版本。
4. 在「网站管理」页面添加网站（域名、根目录、下拉选择 PHP 版本），再点「启用」。
5. 回「控制中心」点「一键启动」，浏览器访问 `http://域名:端口/`。

目录结构：

``` text
RT\
  rt.exe
  nginx\nginx-1.24.0\   自动扫描登记（nginx.exe + conf\nginx.conf）
  php\php8.2.37nts\     自动扫描登记（php-cgi.exe + php.ini）
  config\               app.json、sites.json、php_versions.json、nginx_versions.json、backup\
  logs\rt\rt.log        RT 自身日志（超过上限轮转为 rt.log.1）
```

Nginx 每个版本的 `conf\nginx.conf` 只在「登记版本」时由 RT 写入一次固定模板（全局块、events、
http 基础配置、日志日期 map、上传与超时、错误页、`include vhosts/*.conf;`），原文件先备份；
之后运行期 RT 不再改写主配置，用户可以按需手工调整（RT 只校验是否挂载了 `vhosts/*.conf`）。
具体站点全部位于 `conf\vhosts\<域名>.conf`，停用改名为 `<域名>.conf.bak`。

升级与迁移：直接替换 `rt.exe` 即可，`config\` 与 `logs\` 会继续沿用；
如需回退配置，使用「系统设置 → 配置备份 → 恢复选中」，恢复后重启 RT。

## AI 编程助手使用方式

在 TRAE 或 Codex 中打开本项目目录，先要求 AI 阅读：

-   `RT_PROJECT_SPEC.md`
-   `AGENTS.md`
-   `README.md`

建议从项目初始化阶段开始，按需求规格书中的阶段逐步开发。每个阶段完成后先编译、测试和人工验收，再进入下一阶段。

## 第一条开发指令

``` text
请先完整阅读项目根目录中的 RT_PROJECT_SPEC.md、AGENTS.md 和 README.md。

这些文件是 RT Server Manager 1.0 的正式需求、技术规范和开发约束。

当前先不要实现全部功能。先检查项目目录，制定 Rust 项目初始化方案，确定 Win32 API 与 GDI / Direct2D 的具体实现方式和必要依赖，然后创建基础项目结构。

第一阶段只实现最小可运行的原生 Windows 主窗口、左侧导航、右侧工作区、底部状态栏和基础 JSON 配置读写。

严格遵守 AGENTS.md。禁止 HTML、CSS、JavaScript、WebView、Electron、Node.js 和 egui。

完成后执行格式检查、cargo check 和适用的测试，汇报修改文件及真实验证结果，然后暂停等待确认，不要自动进入下一阶段。
```

## 当前开发状态

第一阶段（项目基础）已完成：

-   Rust 项目初始化，产物为 `rt.exe`（Win32 原生窗口，无 WebView / egui）。
-   主窗口、左侧导航（7 项）、右侧工作区与底部状态栏。
-   浅色主题、GDI 双缓冲自绘与 DPI 缩放。
-   `config/app.json` 读取与原子写入，配置损坏时不覆盖原文件。
-   RT 自身日志写入 `logs/rt/rt.log`。

第二阶段（PHP 管理）已完成：

-   PHP 目录登记：原生目录选择对话框，检测 `php.exe` / `php-cgi.exe` /
    `php.ini` / `ext` 目录，读取 PHP 版本、架构（x64 / x86 / ARM64）与线程模式（TS / NTS）。
-   多版本登记写入 `config/php_versions.json`，支持设置默认版本（写回 `config/app.json`）。
-   PHP FastCGI 启停：默认只监听 `127.0.0.1`，启动后轮询端口确认就绪；
    停止前用 PID + 映像路径 + 创建时间三元组校验身份，避免 PID 复用误杀。
-   端口分配与冲突检测：按版本给出默认端口，冲突时报告占用端口与进程信息，
    不会自动结束占用进程；运行中的版本禁止修改端口。
-   PHP 页实时状态：运行中显示 PID、启动时间、监听地址，2 秒定时监控进程退出并更新状态。
-   php.ini 常用 10 项图形化配置（内存限制、上传大小、执行时间、时区、错误显示/日志、扩展目录等），
    保存前自动备份，只替换目标键所在行并保留缩进与注释。
-   所有配置修改均先备份再原子写入，备份保存在 `config/backup`（每个标签保留 20 份）。

第三阶段（Nginx 管理）已完成：

-   Nginx 目录登记：检测 `nginx.exe`、`conf/nginx.conf`、`logs` / `temp` 目录与目录可写状态，
    读取版本号（`nginx -v`）与可执行文件架构；缺文件或不可写时拒绝登记并说明原因。
-   多版本登记写入 `config/nginx_versions.json`，支持设置默认版本（写回 `config/app.json`）。
-   单实例运行：RT 同一时间只管理一个自己启动的 Nginx，启动其他版本前会先确认并停止当前实例。
-   配置测试与重载：`nginx -t` 校验通过后才允许启动与 reload；测试输出直接展示在对话框中。
-   启停与重启：通过 PID 文件定位主进程，进度状态在后台线程执行，2 秒监控进程退出并更新界面。
-   身份校验：停止、重载、监控都使用 PID + 映像路径 + 创建时间三元组，
    目录中已存在非 RT 启动的 Nginx 时会拒绝操作并提示手动停止，绝不按进程名批量结束。
-   HTTP 端口不归 Nginx 版本管理：监听端口属于网站（在「网站管理 → 添加 / 编辑网站」中设置），
    Nginx 页不再显示端口，也不提供修改端口功能；RT 运行期不再改写 `nginx.conf`。

第四阶段（网站管理）已完成：

-   网站登记写入 `config/sites.json`：名称、域名、根目录、PHP 版本绑定、监听端口、首页与日志字段。
-   域名、端口与根目录校验：域名格式、重复域名（不区分大小写）、端口 1–65535、根目录必须存在。
-   虚拟主机配置生成：每个网站生成 `conf/vhosts/<域名>.conf`，`listen` 使用网站自己的监听端口；
  主配置只在登记 Nginx 版本时用 RT 标准模板写入一次，运行期不再修改。
-   启用 / 停用：启用写入 `<域名>.conf`（存在 `.conf.bak` 时一并清理），停用把 `<域名>.conf`
  改名为 `<域名>.conf.bak`。Nginx 运行中时先 `nginx -t`，通过才 reload，失败时回滚；
  Nginx 未运行时只改配置文件并提示「启动后生效」，因此停用后仍可随时再次启用。
-   PHP 版本绑定：`fastcgi_pass` 使用网站绑定的 PHP 版本端口（版本运行中取实例端口，
  未运行时取该版本登记的 FastCGI 端口）；Nginx 运行中启用时若绑定的 PHP 未启动会明确报错。
-   多网站可用各自的监听端口，同一端口内通过 `server_name` 区分；访问地址显示为 `http://域名:端口/`。
-   打开网站根目录 / 站点配置 / 浏览器访问，便于验收；删除网站只删除登记，不删除网站根目录。
-   站点配置与 `sites.json` 修改前均自动备份到 `config/backup`。

第五阶段（统一服务控制）已完成：

-   控制中心新增「一键启动 / 一键停止 / 一键重启」，按钮可用性跟随真实运行状态与忙碌状态。
-   一键启动顺序：检查 Nginx 版本 → 校验并补齐 `conf/vhosts` 与主配置 include
  → 清理未登记站点配置 → 启动默认 PHP 版本与启用网站绑定的 PHP 版本
  （已在运行则跳过）→ 刷新启用网站的虚拟主机配置 → `nginx -t` 通过后启动 Nginx。
-   启动失败即中止并清理本次启动的 PHP 进程，逐步骤展示成功 / 失败原因，不影响外部程序。
-   一键停止：先优雅停止 Nginx，再逆序停止 RT 管理的 PHP 实例；单步失败继续执行并汇总错误。
-   一键重启：先停止再按启动流程重启；停止 / 重启前提示受影响的网站，需二次确认。
-   所有操作在工作线程串行执行，界面保持响应；结束后更新运行状态、状态栏与日志。

第六阶段（日志中心）已完成：

-   日志来源按 spec 11.1 汇总：RT 自身日志、各 PHP 版本的 `error_log`（取自 php.ini）、
    各 Nginx 版本的 `error.log` / `access.log`、各已启用网站的 `logs/rt-<站点>-*.log`。
-   增量读取：记录文件偏移量，轮询间隔取自配置（默认 1 秒，限制 300~5000 毫秒），
    单次最多读取 64 KB；文件截断、轮转或被替换时自动重置偏移并重新开始。
-   显示能力：自动跟随最新行、滚轮滚动（来源列表与内容区分别滚动）、
    暂停 / 继续、关键字搜索、ERROR / WARN / INFO 级别过滤、显示文件路径与大小。
-   其他操作：打开原始日志、打开日志目录、清空显示（只清界面，不删除磁盘文件）、刷新来源。
-   内存中最多保留 2000 行，超出后丢弃最旧内容并在信息行提示。

第六阶段（环境诊断）已完成：

-   一键诊断与单项诊断（PHP / Nginx / 网站 / 端口），全部在后台线程执行，界面保持响应。
-   PHP 检查：目录、`php.exe`、`php-cgi.exe`、`php.ini`、可执行性与版本输出、`ext` 目录、
  常用扩展是否启用、FastCGI 进程身份与端口占用。
-   Nginx 检查：目录、`nginx.exe`、可执行性、主配置可读性、`vhosts` 挂载、日志 / 临时目录、`nginx -t` 语法、进程身份。
-   网站检查：根目录、首页文件、绑定 PHP 的运行状态、站点配置、本地 HTTP 可访问性（带 Host 头的真实请求）。
-   端口诊断：读取系统 TCP 监听表，显示监听地址、PID 与程序名；
  同一可执行文件的 Nginx 主 / 工作进程不计为冲突，外部占用只报告不结束。
-   结果分为正常 / 警告 / 错误 / 未检测，点击结果行查看完整说明，可一键复制诊断报告到剪贴板。
-   诊断过程中不会启动、停止或结束任何进程。

第七阶段（托盘与备份）已完成：

-   系统托盘：图标 + 提示文本（实时显示服务状态）、双击打开主界面、右键菜单
  （打开主界面、查看 Nginx 状态、查看 PHP 状态、打开默认网站、一键启动 / 停止 / 重启、设置、退出 RT）。
-   关闭窗口时隐藏到托盘（设置项，默认关闭）；退出 RT 时是否停止服务可配置（默认停止）。
-   退出流程：按设置先停止 RT 管理的服务再退出；端口、PHP / Nginx 进程与设置保持一致。
-   配置备份：手动备份会把 app.json、sites.json、php / nginx 版本登记、各版本 php.ini、
  Nginx 主配置与 RT 生成的站点配置复制到 `config/backup/manual-<时间戳>/` 并写入 manifest。
-   配置恢复：仅手动备份可恢复；恢复前自动备份当前状态，并保留 `restore-*` 单文件回滚备份；恢复后提示重启生效。
-   设置页可点击切换「关闭窗口时隐藏到托盘」「退出 RT 时停止服务」「修改前自动备份」，
  修改立即写入 `config/app.json`（写入前自动备份原文件）。

第八阶段（整体测试与发布）已完成：

-   完整功能回归：7 个页面全部可用，单测 137 项 + 真实 PHP / Nginx 检测 2 项通过。
-   绿色目录测试：仅复制 `rt.exe` 到新目录（无 config、无 logs），从其他工作目录启动后
  自动创建 `config/`、`logs/`，登记环境后一键启动成功，HTTP 返回 200，退出时按设置停止服务。
-   异常测试：配置损坏时窗口仍可启动、状态栏红字提示「原文件未修改」；
  Nginx 端口被外部程序占用时一键启动失败并给出失败步骤，本次启动的 PHP 被清理，外部占用进程未被结束。
-   进程安全：停止 / 退出只处理 RT 管理且身份校验通过的进程；外部监听的端口与外部 PHP 进程保持运行。
-   配置兼容：BOM、缺失字段、未知字段、schema 版本与损坏配置均有单元测试覆盖。
-   网站表单：添加 / 编辑网站的「PHP 版本」改为下拉选择已登记版本（含「纯静态」），
  并新增「监听端口」输入框（默认 80，可随时修改）；已启用站点也可直接编辑，
  保存后自动重新生成配置并重载 Nginx。
-   启动保护：一键启动前清理不属于当前登记的 RT 生成站点配置，避免旧站点继续占用 Nginx 默认 server。
-   站点配置改为 `conf/vhosts/<域名>.conf`，停用改名 `.conf.bak`；一键启动自动迁移旧的
  `include rt/sites/*.conf;`，网站列表显示绑定的 PHP 版本名称。

最新迭代（端口归属调整与启停修复）：

-   Nginx 主配置只在「登记版本」时写入 RT 模板；运行期（一键启动、启停站点、编辑网站）
  RT 不再改写 `nginx.conf`，只校验是否挂载 `include vhosts/*.conf;`，失败时如实报错并提示重新登记。
-   取消 Nginx 管理页的端口显示与「修改端口」按钮，端口改由网站持有（`sites.json` 的 `http_port`），
  在添加 / 编辑网站时设置，并直接写入站点配置的 `listen`。
-   启用 / 停用不再要求 Nginx 正在运行：Nginx 未运行时只改配置文件并提示「启动后生效」，
  重启服务后自动应用，因此停用后可以随时再次启用。
-   控制中心「当前进度」显示 RT 自身日志尾部；默认窗口尺寸调整为 1040 × 700。
-   启动自动检测：扫描程序目录下 `nginx\*` 与 `php\*` 自动登记可用版本（兼容 PHP 启动警告输出）；
  默认版本缺失或已失效时自动指向最后登记的版本。
-   Nginx 主配置统一模板：worker_processes 4、40960 连接、日志日期 map、50m 上传、错误页与
  `include vhosts/*.conf;`；登记版本时写入并备份原文件。

第一版（RT Server Manager 1.0）功能已全部实现。已知限制见 `RT_PROJECT_SPEC.md`
与各阶段汇报：列表无滚动条、托盘图标为系统默认图标、`auto_backup` 开关暂未参与备份判断、
开机启动项未实现、恢复配置后需重启生效。
