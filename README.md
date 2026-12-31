# RT Server Manager（RTSM）

Windows 本地 PHP + Nginx 环境管理工具。绿色便携、原生 Win32 界面，不需要 Node.js、Electron 或 WebView，
在同一个窗口里完成版本登记、网站配置、一键启停、日志查看与环境诊断。

当前版本 **1.2.2** ｜ 更新记录见 [CHANGELOG.md](CHANGELOG.md)

![控制中心](docs/images/dashboard.png)

## 特性

- **一键启停**：按「PHP FastCGI → 网站配置 → Nginx」顺序启动；失败时自动清理本次启动的进程，并在状态栏与运行日志写明失败的步骤与原因。
- **软件一键安装**：内置 Nginx / PHP / MySQL 等版本目录，按分类下载官方压缩包并自动解压到对应目录，已安装的可直接卸载，也可一键打开安装目录。
- **PHP 开箱可用**：登记 PHP 版本时自动补全 php.ini（扩展目录、时区、内存与上传限制、错误日志、上传/会话目录）并启用常用扩展，已有配置只补缺失项、不覆盖。
- **配置分离**：站点配置写入 Nginx 的 `conf/vhosts/<域名>.conf`，不覆盖你手工维护的 `nginx.conf`（RT 只在登记版本时生成一次标准主配置）。
- **停止可控**：一键停止 / 退出前先列出受影响的实例；Nginx 优先优雅停止，超时再快速停止。
- **域名可选可填**：编辑网站时域名既能从内置的 20 个本地域名里选，也能直接输入任意自定义域名；已被其他网站占用的域名不会出现在候选里。
- **按站点开放局域网**：勾选「允许局域网访问」后该站点监听 `0.0.0.0`，同一局域网的其他设备可用 `http://<本机IP>:<端口>/` 访问；默认为关闭，只监听 `127.0.0.1`。
- **本地安全**：站点与 FastCGI 默认只监听 `127.0.0.1`；端口冲突只报告占用进程，不自动结束任何外部进程；不会自动修改防火墙或 hosts。
- **配置保护**：写配置前自动备份（仅在内容变化时），支持手动备份与恢复；解析失败不会覆盖原文件。
- **原生性能**：Rust + Win32 GDI 自绘界面，单文件 `RtServerManager.exe`，无运行时依赖。

## 界面预览

| 网站管理 | 日志中心 |
| --- | --- |
| ![网站管理](docs/images/sites.png) | ![日志中心](docs/images/logs.png) |

| 系统设置 |
| --- |
| ![系统设置](docs/images/settings.png) |

## 功能概览

| 页面 | 能做什么 |
| --- | --- |
| 控制中心 | 服务状态 / 版本配置 / 站点统计三张卡片、运行日志、一键启动 / 停止 / 重启 |
| 网站管理 | 添加网站（域名可选择或直接输入、端口、根目录、绑定 PHP 版本、允许局域网访问）、启用 / 停用、打开站点与配置 |
| PHP 管理 | 登记 PHP 目录（自动检测版本、架构、线程模式）并自动初始化 php.ini、修改 FastCGI 端口、编辑常用配置、打开根目录 |
| Nginx 管理 | 登记 Nginx 目录、设置默认版本、配置测试、重载、打开 nginx.conf / 日志目录 / 根目录 |
| 日志中心 | RT 运行日志、PHP 错误日志（有文件才显示）、站点访问 / 错误日志；级别与关键字过滤、暂停、清空显示 |
| 环境诊断 | PHP / Nginx / 网站 / 端口检查，一键诊断或单项诊断，可复制报告 |
| 软件管理 | 内置 Nginx / PHP / MySQL / Redis 等版本目录，分类浏览后一键下载安装、卸载或打开安装目录，下载进度显示在条目行内 |
| 系统设置 | 托盘、自动备份、开机启动、自动检测、日志刷新间隔、配置备份与恢复、操作系统信息 |

窗口右上角提供「置顶」开关，可让 RT 窗口保持在其他窗口之前。

## 运行要求

- Windows 10 / Windows 11 x64
- 本机已有 PHP（需要 `php-cgi.exe`）与 Nginx，或把它们分别放到程序目录的 `php\`、`nginx\` 子目录下
- 无需安装任何运行时；`RtServerManager.exe` 可直接复制运行

## 快速开始

1. 从 [Releases](https://github.com/philips2099/rt-server-manager/releases) 下载最新的 `RtServerManager.exe`。
2. 放到一个可写目录（例如 `D:\RT`）后双击运行。首次运行会自动创建 `config\` 与 `logs\`。
3. 「Nginx 管理」→ 添加 Nginx 目录；「PHP 管理」→ 添加 PHP 目录。RT 会检测版本并登记。
4. 「网站管理」→ 添加网站：名称、域名（可从下拉选择或直接输入）、根目录、HTTP 端口、下拉选择 PHP 版本（也可选「纯静态」），需要局域网访问时勾选「允许局域网访问」→ 点「启用」。
5. 回「控制中心」点「一键启动」，浏览器访问 `http://localhost:端口/`。

> 关闭窗口默认隐藏到托盘，双击托盘图标可恢复；托盘菜单也可以启动 / 停止 / 重启全部服务。

## 域名与 hosts

域名会写入 RT 生成的站点配置，用于三件事：

```nginx
listen 127.0.0.1:<网站端口>;
server_name <域名>;                     # 同一端口上按域名区分站点
access_log logs/rt-<域名>-access.log;   # 日志中心里的站点日志来源
```

以及界面显示的访问地址 `http://域名:端口/`。编辑网站时域名是一个「可选择 + 可输入」的下拉框：内置 `localhost`、`web.test`、`app.test`、`site.test`、`api.test`、`dev.test`、`mgr.test`、`auth.test`、`static.test`、`img.test`、`admin.test`、`blog.test`、`crm.test`、`erp.test`、`shop.test`、`cdn.test`、`sso.test`、`pay.test`、`queue.test`、`cache.test`，已被其他网站占用的域名不会出现在列表中；也可以直接输入任意自定义域名。**RT 不会修改 hosts 文件**，能否用域名访问取决于系统能否把它解析到本机：

- 只有一个网站、端口 80：域名直接填 `localhost`，访问 `http://localhost/`，不需要改 hosts。
- 同一端口放多个网站：给每个站点填不同域名（推荐 `.test` 后缀，如 `myweb.test`），再手动添加 hosts 记录（需管理员权限）：

  ```
  C:\Windows\System32\drivers\etc\hosts

  127.0.0.1 myweb.test
  127.0.0.1 blog.test
  ```

  保存后执行 `ipconfig /flushdns`，再访问 `http://myweb.test/`。

- 不建议使用 `.dev`（浏览器强制 HTTPS）与 `.local`（部分系统走 mDNS）。

## 局域网访问

默认每个站点只监听 `127.0.0.1`，只有本机能访问。需要让同一局域网的其他设备访问时：

1. 「网站管理」→ 选中网站 →「编辑」→ 勾选「允许局域网访问」→ 确定。
2. RT 会把该站点的 `listen` 改为 `0.0.0.0:<端口>`，并重新执行 `nginx -t` 与重载；网站管理页会显示本机地址与局域网地址两条。
3. 在 Windows 防火墙放行该 TCP 端口（首次开启时状态栏与运行日志会提示端口号，RT **不会**自动添加防火墙规则）。
4. 局域网设备访问 `http://<本机IP>:<端口>/`；用域名访问则需在**对方机器**的 hosts 里加上本机 IP 与域名。

PHP FastCGI 始终保持只监听 `127.0.0.1`，浏览器不会直连 PHP；取消勾选即恢复只监听本机。开放到不可信网络前请确认站点里没有调试页面、phpMyAdmin 之类的入口。

## 目录与数据

```
RT目录\
  RtServerManager.exe
  config\
    app.json                 # 主配置（开关、刷新间隔、默认 Nginx 等）
    sites.json               # 网站登记
    php_versions.json        # PHP 版本登记
    nginx_versions.json      # Nginx 版本登记
    backup\                  # 自动备份与手动备份
  logs\
    rt\rt.log                # RT 自身运行日志
    php\                     # 登记 PHP 时初始化的 php.ini 错误日志
  tmp\
    php\upload\              # php.ini 的 upload_tmp_dir
    php\session\             # php.ini 的 session.save_path
  php\<名称>\                # 需存在 php-cgi.exe；软件管理下载的 PHP 解压到这里
  nginx\<名称>\              # 需存在 nginx.exe；软件管理下载的 Nginx 解压到这里
```

- 删除版本或网站只移除 RT 的登记，**不删除**磁盘上的 PHP / Nginx / 网站文件。
- 配置写入采用临时文件 + 原子替换；内容没变化时不会备份也不会写盘。
- 软件管理下载的压缩包统一放在 `tmp\` 下，安装完成后自动删除。

## 行为说明

- **一键启动 / 停止 / 重启与退出 RT 会结束系统中所有 `nginx.exe` 与 `php-cgi.exe`**（包括不是 RT 启动的实例），执行前会二次确认并列出当前实例。若机器上有其他工具在管理 Nginx / PHP，请先确认影响范围。
- **登记 PHP 会静默初始化 php.ini**：目录里没有 `php.ini` 时从官方模板复制；补全扩展目录、时区、内存与上传限制、`cgi.*`、错误日志、上传/会话目录，并启用 curl、fileinfo、gd、mbstring、openssl、pdo_mysql、mysqli、sqlite3、pdo_sqlite、sodium、zip。已有 `php.ini` 只补缺失项、不覆盖已生效的值，修改前自动备份。
- **软件管理解压规则**：Nginx / MySQL 压缩包会把自带的顶层目录改名为条目名放到 `nginx\`、`mysql\`；其他软件统一解压到 `<分类目录>\<条目名>\`；安装检测以目录名完全匹配为准，重复下载会先清理同名目录。
- 站点停用只是把 `conf/vhosts/<域名>.conf` 改名为 `.conf.bak`；再次启用时恢复。
- 修改 Nginx 配置后先 `nginx -t`，通过才会 reload / 启动；配置未变化时跳过重复测试以加快启动。
- RT 1.x 不提供 HTTPS 证书管理（仅保留字段占位）。

## 常见问题

**一键启动提示端口被占用**
提示里会给出占用进程的 PID 与名称。请修改该网站端口（网站管理 → 编辑）或关闭占用程序；RT 不会自动结束外部进程。

**域名打不开 / 显示其他站点**
先确认 hosts 记录是否正确（或改用 `localhost`），再看网站是否已「启用」、Nginx 是否在运行；同一域名不能登记两次（不区分大小写）。

**nginx -t 未通过**
打开「日志中心 → RT 运行日志」查看具体输出；也可在「Nginx 管理」点「配置测试」单独验证。

**退出后服务还在 / 服务被意外停止**
退出 RT 固定结束所有 Nginx / PHP 进程；如果你希望服务继续运行，请用托盘图标隐藏窗口而不是退出。

**想恢复到之前的配置**
「系统设置 → 配置备份」选择手动备份 →「恢复选中」；恢复前会自动备份当前状态，恢复后建议重启 RT。

## 从源码构建

```powershell
cargo build --release
```

- Rust stable，目标平台 Windows x64；无第三方 GUI 依赖。
- 图标由 `build.rs` 调用 Windows SDK 的 `rc.exe` 编译进 exe；找不到时可设置环境变量 `RT_RC` 指定路径，否则回退系统默认图标。

## 发布

推送 `v*` 形式的标签后，GitHub Actions 会自动构建 `RtServerManager.exe` 并创建 Release，更新记录取自本仓库的 `CHANGELOG.md`：

```powershell
git tag -a v1.2.2 -m "RT Server Manager 1.2.2"
git push origin v1.2.2
```

也可以在 Actions 页面手动运行「发布」工作流，填写已有标签补发 Release。

## 更新记录

见 [CHANGELOG.md](CHANGELOG.md)，当前版本 **1.2.2**。

## 作者

By philips2099 ｜ 仓库：<https://github.com/philips2099/rt-server-manager>
