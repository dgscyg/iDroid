<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# iCloud / APNs / App Store / FairPlay 移植踩坑汇总

本文档汇总 `feat/icloud-appstore-port` 分支（基准 `upstream/main` `4dd8a9ad`，代码提交至 `d5c739f4` 并完成临时诊断日志清理）在无 SEP 的 Android / iDroid 上打通 **App Store、FairPlay 自动解密、APNs 独立推送、iCloud Photos、iCloud Drive（Files）**，以及排查 **Music / Find My / Watch** 边界过程中踩过的关键坑、根因与已验证修复。

相关专题文档：
- APNs 证书签发与导入：[apns-setup.md](apns-setup.md)
- FairPlay arm64e 凭证中继：[fairplay-credential-relay.md](fairplay-credential-relay.md)
- 历史阶段排查记录：[icloud-appstore-progress.md](icloud-appstore-progress.md)

---

## 一、App Store 登录、2FA 与购买流程

| # | 现象 / 报错 | 根因 | 修复 / 规避（参考提交） |
| --- | --- | --- | --- |
| 1 | 商店卡“正在加载”/ `MZPurchaseDaap` HTTP 500 / `sapd /sign` 503 | `sapd` 的 `httpc.rs` 不支持 Apple 返回的 HTTP/1.1 `Transfer-Encoding: chunked`，`setupCert.plist` 拉取失败导致预热未完成 | 补全 `chunked` 解码（`38bd5a6d`） |
| 2 | 免费 App `buyProduct` 失败或反复弹密码框（`fail=2002`） | ① 旧逻辑用 payment-sheet 的旧 PET 覆盖了 `appstored` 刚在 Round-2 轮换出的新 `X-Token`；② `NativeBuyFallback` 缺 Anisette 请求头；③ 重写 `storeGuid` 后未同步重算 `kbsync` | 保留新轮换 `X-Token`、补全三通道 Anisette 头、同步重算 `kbsync`（`19fb0c1e` / `670b7ebc`） |
| 3 | `Configurator` 认证后 `buyProduct` 返回条款/参数异常 | `salableAdamId` 未按字符串格式发送；`Configurator/2.18` 请求与签名头和原生不一致 | 统一 `salableAdamId` 为字符串、对齐 `MZFinance_cfgClean` / `MZFinance_mac` 与 `cs=0`（`0d458bd1` / `ae836029`） |
| 4 | **取得应用时输入一次密码后对勾转圈，又拉起第二次密码框，二次输入后正常下载** | `cfg_hop` 日志证实首轮在 `hop=1` 命中无 `x-responding-instance`（`ri=0`）的 nginx `500 Internal Server Error` HTML 诱饵（`len=170`）；`rw_auth_configurator_is_shield_decoy()` 原先只重试 `204/301/302/403/404/503`，漏掉了 **`500/502/504`**，且未重试瞬时 SAP cert/setup 错误 | 将 `ri=0` HTTP `500/502/504` 纳入 commerce shield 诱饵并重试瞬时 `cfg_auth` SAP cert/setup 错误（`fd8a6989` / `4b996305` / `fd0be723`） |
| 5 | 已有有效会话时点免费 App 仍弹密码框 | 第一轮未优先使用本地持久化 `cfg_sess` 接管 | Round-1 免费 App 在有 `cfg_sess` 时免密接管（`4b718383`）；付费 App 或 `fail=2034`（token 过期）仍正常放行密码框，遇到付费 `2019` 不误清 `cfg_session`（`b3640f02`） |
| 6 | App Store 列表图标 / 横幅异常（`.heic`） | `ipc` 查询 `qlimit` 返回 `0` 导致 HEIC RPC 背压阻塞 | 对未显式设置的端口按默认 `qlimit=5` 上报（`06a72a0f`），且 `port_set_attributes` 不把默认 `5` 写回成显式值（`9ab8a0c0`） |
| 7 | `idroid-inject.conf` 合并或重打包后漏掉进程 | 列表遗漏导致 `dasd`/`assetsd`/`ckdiscretionaryd`/FileProvider 未被注入 | 恢复并核对 `guest/store/idroid-inject.conf`（`f4fcb0ac` / `4f2e2509` / `a69096b8` / `1b2b0e49`） |

---

## 二、FairPlay 自动解密与 arm64e 中继

完整操作步骤与 15 条中继踩坑见 [fairplay-credential-relay.md](fairplay-credential-relay.md)，最易复发的 4 个要点：
1. **新下的 App 打开闪退（`unmatched_selector`）**：Apple 服务端会把新下载 App 的密钥版本号 `kid` 递增（如 `00000002` → `00000003`），需要用新 `.sinf` 补导一份对应 `<USER_8HEX>_<KID_8HEX>.cred`（新旧 `.cred` 共存）。
2. **`unfairplay` 报 `0 hits`**：检查 `probe_export.go` 的 `kid` 列表包含目标 `.sinf` 的真实 `keyID`，不要写死 `{1, 2}`。
3. **二进制传输截断（`Bus error`）**：`adb exec-in ... tee` 易因管道提前关闭截断文件，必须用 `tar -cf` + `adb exec-in run-as dev.idroid.panel tar -xf -`。
4. **路径与 `kbsync` 长度**：guest `/tmp` 映射宿主 `files/root/private/var/tmp`；Intel macOS `Music.app` 返回 `196 B` `kbsync` 小于 arm64e 的 `212 B`，须按 `fairplay-relay-swap.sh` 扩容并恢复 `orig_kbs_ptr` 避免 `FPDispose` 崩溃。

---

## 三、APNs 独立推送（`apsd`）与 iCloud 同步依赖

完整步骤见 [apns-setup.md](apns-setup.md)。核心踩坑：
1. **iCloud 同步同样依赖 APNs**：不只是 2FA 弹窗和第三方通知，iCloud Photos / Drive（CloudKit）也依赖 `apsd` 长连 `courier.push.apple.com:5223` + `launchd` `LaunchEvents` 来实时唤醒 `bird` / `cloudd` / `fileproviderd` / `ckdiscretionaryd`。
2. **`albert.apple.com` 强制 FairPlay 签名**：自 2026-09 起无法再用裸 CSR 离线申请推送证书；必须在已关 SIP 的 macOS 隔离拷贝 `apsd` + 临时钥匙串中补 `CSSM_KEYATTR_EXTRACTABLE` 签发专属 `apns_identity.p12`（零触碰宿主机 `apsd.keychain`）。
3. **`.p12` 权限与封装陷阱**：
   - 权限不是 `0600` 会被安全检查拒绝（`errno=13`），且建议主路径（`/private/var/hakios_sapd/`）和沙箱回退路径（`/private/var/mobile/Library/ApplePushService/`）各放一份。
   - OpenSSL 3 默认 AES/PBES2 封装会导致 `SecPKCS12Import` 报 `-25293`，必须用 `-certpbe PBE-SHA1-3DES -keypbe PBE-SHA1-3DES -macalg sha1`。
4. **`tools/fwprep/launchd.go` 裁剪掉了 `LaunchEvents` 且未递增 `launchdPruneVersion`**：旧版本会剥离系统守护进程的 `LaunchEvents` 与 `com.apple.itunescloudd`；`4f2e2509` / `7ea642e3` 修改规则后因 `launchdPruneVersion` 仍停在 `p1-2-v35`，已有设备在开机时直接走了 `pruneLaunchdCache()` 早退。`a69096b8` 将版本递增为 **`p1-2-v36`**，实机已确认 `.launchd.pruned` 更新且 `com.apple.itunescloudd` 恢复进 `launchd.plist`（不在 `disabled.plist`）。
5. **旧 `apns_token.txt` 干扰**：切到原生独立 `apns_identity.p12` 后务必删除静态 `apns_token.txt`，避免 `akd` 继续读旧值。实机已确认 `apsd` 日志打印 `loaded standalone P12 identity (p12_bytes=1693 cert_bytes=674)`。

---

## 四、iCloud Photos 与 `dasd` / `BGSystemTaskScheduler`

| # | 现象 / 报错 | 根因 | 修复（参考提交） |
| --- | --- | --- | --- |
| 1 | iCloud Photos 完全不同步 | `nebulad` 被禁用；`dasd` 通过 CoreDuet 上下文 / MNP 拦截同步任务（`buddyComplete`、`userRequestedBackup`、`externalConnected`、`eligibleForRunning`） | 恢复 `nebulad`（`d223a8e5`），hook 全部 `_DAS*Policy` 并对同步白名单放行（`fafe80bd` / `06a72a0f` / `3eecc589` / `66aa4872`） |
| 2 | `BGSystemTaskScheduler` 导致崩溃或任务静默丢弃 | 代理对象未处理完整造成 `SIGSEGV`，且早期逻辑存在任务丢弃 bug 及 `dasd` hook 竞态 | 修复 proxy 崩溃与任务丢弃、消除 `dasd` hook 竞态并扩展到 Drive 守护进程（`55e427d0` / `62b54cf0`） |
| 3 | `dasd` 拦截 `defaultNetwork` / 启动后延迟 | `defaultNetwork` 并发限额返回 `0` 或负数（`-1`、`-12`）；`_DASBootTimePolicy` 要求开机 120s/300s 才放行 `bird` / `fileproviderd` / `ckdiscretionaryd` | 对同步活动放行 `limit <= 0` 与 boot-time MNP，并覆盖 `ckdiscretionaryd.com.apple.bird`（`f71b404b` / `b81b51a3` / `fd8a6989` / `4f2e2509`） |

---

## 五、iCloud Drive（Files）、APFS dataless 与 `bird` 下载链路

| # | 现象 / 报错 | 根因 | 修复 / 状态（参考提交） |
| --- | --- | --- | --- |
| 1 | `bird` 启动即断言退出 | `getiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS)` 要求默认返回 `OFF (1)` | 在 `B_iopolicysys` 默认返回 `1`（`fb6be8a1`） |
| 2 | `iCloudDriveFileProvider` 未被注入 | 实际进程名为 `com.apple.CloudDocs.iCloudDriveFileProvider` | 精确匹配完整 bundle/exec 名（`fb6be8a1` / `282b2ffa`） |
| 3 | `fileproviderd` 崩溃循环（`Non matching personas` / `Code=18`） | `ikernel` 未按 XNU `AUTO_REDEEM` 重置收到的 `persona 200` voucher；早期修复又引入 `proc/ipc` 锁序死锁卡开机 | 按 XNU 语义实现 `AUTO_REDEEM` 与 `BANK_PERSONA_ADOPT_ANY`（`f091220f`），并引入无锁 `proc::self_persona()` 消除死锁（`213dbeef`） |
| 4 | PCS / Keychain 写失败、云盘身份 401 | 无 SEP 下 `akpu` 写失败；`com.apple.sbd` 未就绪或身份未对齐 | `cdpd` / `com.apple.sbd` 兼容与 `kCore` 豁免、对齐 `sbd` iCloud 身份与 BAA opt-out（`cba86d23` / `bebe78f5` / `7de9ae8e` / `7b651ceb`） |
| 5 | 远程文件落地报 `DocumentWharfError.itemChangedInWharfDuringUnload` / `POSIX 70`（旧的 NFS 文件处理） | 缺少 APFS dataless `cmpfs` ioctls / `SF_DATALESS` / `FSIOC_CAS_BSDFLAGS` 语义；且 dataless 占位文件仍上报非零 `st_blocks`、`GET_DIR_STATS` 对普通文件未返回 `ENOTDIR` | 实现 dataless `cmpfs` ioctls 与 `delete(2)`（`da98e799`）；dataless 文件 `st_blocks=0` 且 `GET_DIR_STATS` 返回 `ENOTDIR`（`1e09ad89`）；补 `O_TRUNC`/`ftruncate` 清 dataless、`rename` 刷 inode 缓存、`getattrlist`/`fgetattrlist` 加锁（`a479b8d8`）—— **已实机验证占位符全部落地，`wharf/propagate` 与 `wharf/delete` 清空** |
| 6 | **Files 列表可见文件，但点开下载提示“无法下载，你的设备未能连接服务器”（`NSCocoaErrorDomain:4355` → `NSFileProviderErrorDomain:-1004`）** | `iCloudDriveCore` 反汇编实锤两处：① `-[BRCFileProvidingRequestOperation _provideDocument:]` 调 `[[BRCSystemResourcesManager manager] isNetworkReachable]` 返回 `NO`（`0x1b4a60`）；② `addReachabilityObserver:`（`0x1b4c4c`）直接读取内部原始 `BOOL` ivar `+0x30 = 0` 并同步派发 `networkReachabilityChanged:NO`（`0x1b5044`），取消已入队下载 | 共享 [`rw_probe_os_reachable`](../guest/store/inject_store26.m#L23612)（`SCNetworkReachability` + `nw_path` 实时探测、2s 缓存、`nw_release` 回退），同步 `NetworkReachable` ivar 并 hook `addReachabilityObserver:` / `_setNetworkReachable:` / `reachabilityMonitor:didChangeReachabilityStatusTo:` / `networkReachabilityChanged:` / `BRReachabilityMonitor.isNetworkReachable`（`a9925f21` + `ae2677a4`，**已实机验证 `4355` 消除，预览图与文件大小已可见**） |
| 7 | **下载可见预览图与文件大小，但打开提示“文件已损坏”且变 `0 KB`（`CKInternalErrorDomain:3003 generation counter mismatch`）** | `kernel/bsd_fs.cpp` 计算 `ATTR_CMN_GEN_COUNT` (`0x80000`) 时混入了 Linux `st_ctim`；Linux 上 `setxattr`/`chmod`/`chflags`/`fsctl` 等纯元数据操作都会推进 `st_ctim.tv_nsec`（实机三组 `old ^ new` 末字节全为 `0x00`，与 Android 4ms tick 对齐），导致 CloudKit 在 `CKAsset` 校验阶段误判文件被改写而中止并清空目标文件 | 从 `ATTR_CMN_GEN_COUNT` 移除 `st_ctim`，仅基于 `st_mtim` 与 `st_size` 计算（`99274182`，**已实机验证 `3003` 消失，完整 885,039 B JPEG 落盘**） |
| 8 | **文件已完整落盘（`ff d8 ff e0 ...`），但“文件”App 打开仍提示已损坏 / 变 `0 KB`** | `user.idroid.flags` 已清掉 `UF_COMPRESSED_` (`0x20`) 变为 `0x40` (`@`)，但 `set_guest_flags` 未同步删除 `user.com.apple.decmpfs`，`clone_file` 也未跳过它；且旧版 `is_decmpfs_hidden()` 在清掉 `UF_COMPRESSED_` 后把残留 `decmpfs` 暴露给了 `flistxattr`/`Files`/`QuickLook` | 清 `UF_COMPRESSED_` 时同步移除 `kDecmpfsAttr`、`clone_file` 跳过它（`7ea642e3`）；`is_decmpfs_hidden()` 始终隐藏无 `XATTR_SHOWCOMPRESSION` 的 `com.apple.decmpfs` 并拒绝 guest 直接 `setxattr`/`fsetxattr` 写入（`1b2b0e49`，**已实机验证完整 JPEG 可在 Files 中正常打开**） |
| 9 | **`fsctl` `_IOWR` 被误清零与 `decmpfs` 非原子写入** | `fsctl_call` `default:` 曾无差别清零 `_IOWR` 调用方缓冲；`set_dataless_cmpfs_attrs` 未在失败时回滚 xattr/flags；`find_sync_root_inode` 未区分 `include_self`；`fs_call` 留有死 `B_fsctl`/`B_ffsctl` 分支 | 显式处理 `0xc0184a4fu`（`APFSIOC_UPDATE_PURGENCY_RESTORE`）与 `0xc0304a6fu`（`APFSIOC_SET_PURGEABLE_EXT`），`default:` 仅清零纯 `_IOR`；`set_dataless_cmpfs_attrs` 改为先写 xattr+flags 再 `truncate(0)` 并带回滚与失败日志；修正 `find_sync_root_inode(include_self)` 并删除死分支（`d5c739f4`） |

### 容易误导排查的“噪音 / 陈旧残留”
以下日志/文件已逐一排除，不要被带偏：
- `bird` 的 `SqliteErrorDomain:12`（`item not found` / `no result found`）：`libprequelite` 常规空查询；
- `cloudd` 的 `CKInternalErrorDomain:1050/2036`、`5006/5007 Manatee`（非 ADP/无 SEP 预期）；
- `bird` 的 `FP -2001/-2014`（查询 `iCloudDriveFileProviderManaged` 托管域，正常不存在）；
- `csops_audittoken` `errno 0x22`（`ERANGE`）：正常两步缓冲探测尺寸；
- `fcntl(fd, 0x5a)`：SQLite `F_OFD_SETLK`（返回 `0`）；
- `CloudDocs/account_session_open_error_info`、`corrupted_db_info`：早期（修复 `da98e799`/`1e09ad89` 前）留下的陈旧时间戳文件；
- `Apply-Host-DNS.command`、`556/set-timezone.sh`：修复 `99274182` / `1b2b0e49` 之前就被中止下载截断成 `0 B` 的陈旧文件（磁盘本身已空，非新下载回归）。

---

## 六、内核、构建、CI 与调试工具链踩坑

1. **`EVFILT_MACHPORT` trailer 越界与 `kCore` 守护**：`kevent.cpp` 原硬编码 `got + 68`，应使用 `ipc::trailer_size(opts)` 并做边界检查；将 `nsurlsessiond` / `identityservicesd` 加入 `kCore`（`9ab8a0c0`）。
2. **`pthread_create` interpose 坑**：不能修改调用方的 `const pthread_attr_t *`，也不能对 Darwin 浅拷贝的 `pthread_attr_t` 调 `pthread_attr_destroy`（`4f2e2509`）。
3. **诊断日志分流遗漏**：新增 `itunescloudd` / Find My 诊断时，`a69096b8` 漏加 `rw_store_should_tee_appstore_diag()` 导致 `appstore_diag.log` 无输出；`1b2b0e49` 补齐，且 `d5c739f4` 在 `fm_nsurl` 改用零 PII 限频 `rw_log()` 绕过 `rw_gsa_diag_append()` 的提前返回。早期共享 128 条上限曾吞掉 `bird4355` 栈（`4f2e2509` 已加独立配额；临时 `bird4355`/`birdsql12` 回溯现已清理）。
4. **`inject_store26.m` 编译环境与 CI**：该文件依赖 `-fobjc-arc` 与 iOS SDK，仅在 macOS Xcode runner 编译，推送前需格外人工核对前向声明、符号、格式串与头文件。GitHub macOS Xcode 27.2 runner 的 `actool` 偶发 `AssetCatalogAgent` `nil` 崩溃（与代码无关，见 `50524057049`）。
5. **`nw_release` 在 `-fobjc-arc` 下可能未导出**：用 `dlsym(RTLD_DEFAULT, "nw_release")` 失败时需回退到 `os_release` / `objc_release`，否则会静默跳过 `nw_path` 探测（`a9925f21`）。
6. **`tools/fwprep` 与宿主测试已知差异**：`tools/fwprep/data_test.go` 存在历史 `prepareData` 参数数量不匹配（`./with-apfs.sh build` 正常）；x86_64 上 `./with-apfs.sh vet` 需传 `.` 而非手列 arm64-only 文件；`tests/host/xattrtest.cpp` 有既有的 `O_SYMLINK` 差异；Linux 容器内 `clang++ -fsanitize=address,undefined` 缺 `libclang_rt.asan`，运行 `storetest` 请改用 `g++ -fsanitize=address,undefined`。
7. **Android / toybox 与 Windows PowerShell 坑**：
   - toybox `grep` 不支持 `a\|b`，需用 `grep -E 'a|b'`（日志加 `-a`）；toybox `find` 不支持 `-ls`，`getfattr` 不支持 `-e`，`dd` 需把 `2>/dev/null` 放进 `sh -c`。
   - 裸 `adb shell run-as ... 'a b' 'c|d'` 会被剥掉内层单引号，需外层套双引号：`adb shell "run-as dev.idroid.panel ... 'inner'"`。
   - PowerShell 下 `cmd /c` 不会正确转义单引号 `'...'`，拉取含空格路径的二进制文件建议用 Python `subprocess.run`；`python3.bat` 拒绝多行 `-c`，需写 `.py` 文件执行。
   - PowerShell 不要把 `Select-String -Context` 的输出直接再管道进 `Select-String -NotMatch`（会丢失匹配上下文格式）；粘贴脚本块时 `'@` 与 `[IO.File]::WriteAllText` 需分开放置以免丢换行。
   - `files/ikernel.args` 按行读取 `argv`，标志与值必须分行写，测完务必 `rm -f files/ikernel.args` 恢复性能；`Set-Content -Encoding UTF8` 会写入 UTF-8 BOM（`ef bb bf`），导致 `ikernel` 报 `cannot load /--log: errno 2`，统一改用 `[IO.File]::WriteAllText(..., [Text.UTF8Encoding]::new($false))`（纯 LF）+ `adb push` + `run-as cp` 并用 `xxd` 确认首字节为 `2d2d`。
   - app 用户扫全 `/proc` 很慢（约 8 秒），始终先用 `ps -o pid= -u $(id -u)` 过滤；查 guest 进程名用 `ps -A -o PID,COMM`（普通 `ps -A` 只显示 `libikernel.so`）。

---

## 七、当前已知边界与后续规划

1. **已验证完成项**：
   - App Store 登录 / 2FA / 条款 / 双弹密码框 / 图标横幅、FairPlay 自动解密、APNs 独立推送（`loaded standalone P12 identity`）、iCloud Photos 同步、iCloud Drive 占位符同步及新文件下载与在“文件”中打开均已实机验证通过。
   - 临时诊断日志已清理：`kernel/ipc.cpp`（`fp_ql_logs`）、`kernel/bsd_fs.cpp`（`wharf` / `cas_flags` / `setattr` / `decmpfs set` 成功日志，保留失败专用 `fail_log`）及 `guest/store/inject_store26.m`（`bird4355` / `birdsql12` 回溯）。
2. **长期根治（内核/系统层统一修复异步可达性通知，避免逐个守护进程打补丁）**：
   - **背景**：`Files`/`bird`（`BRCSystemResourcesManager`）与“设置”（`AKNetworkObserver`）都表现为“同步查询 `SCNetworkReachabilityGetFlags(0.0.0.0)` 返回 `sc=1/0x2` 可达、`cloudd` 也能正常联网，但守护进程内部 `_isNetworkReachable` 却一直停在 `0`”。根因是 `ikernel` 缺少异步网络状态变更事件通道：
     - `PF_ROUTE`（`kernel/bsd_net.cpp` `open_route_socket`）仅是连向自身的 `AF_UNIX` 应答队列，不会下发真实 `RTM_ADD` / `RTM_NEWADDR` 事件；
     - `PF_SYSTEM`（`kernel/bsd_net.cpp:2566`）注释已注明 `configd needs an event socket even when no events arrive`，`configd` / `SCDynamicStore` 拿不到真实网络切换通知；
     - `necp` 仅实现了 `B_necp_open` / `B_necp_client_action` 的部分子命令（其余 `ENOTSUP`，未接 `necp_session_*`）；
     - 守护进程启动早期若早于 `network-v4` / `network-dns.lock` 就绪，或依赖 `nw_path` / `configd` 异步回调更新状态，就会永久卡在 `0`（例如 `bird` 在 `addReachabilityObserver:` 时读原始 ivar `+0x30 = 0` 并回调 `networkReachabilityChanged:NO` 取消已入队下载）；同时 `rw_probe_os_reachable` 中 `nw_path_evaluator_create_for_endpoint(NULL, NULL)` 在 `bird` 返回 `nw=-1` 也需一并核查。
   - **后续方向**：顺着 `BRCSystemResourcesManager` / `BRReachabilityMonitor` 实际监听的 API（`SCNetworkReachability`、`SCDynamicStore`、`NWPathMonitor`、`necp`）核对缺失的状态查询与事件投递，在 `ikernel` / `configd` 侧补齐初始可达性状态与路由变更事件推送，后续逐步收敛并移除针对单个守护进程（`bird`、`Preferences` 等）的可达性 hook。
3. **其余未闭环边界（按模块记录，供后续迭代）**：
   - **iCloud Drive “移除下载”（`evictItem`）**：完整落盘的 `885,039 B` JPEG 已可见“移除下载”菜单，但触发后仍未完成逐出。最新 `appstore_diag.log` 中 `fileproviderd` 报 `NSFileProviderErrorDomain:-2014/-2001`、`NSCocoaErrorDomain:4099`、`NSCocoaErrorDomain:3328`（`NSFeatureUnsupportedError`，后续排查重点）及 `NSPOSIXErrorDomain:20`（`libfssync.VFSFileError:1`）；两个早期已变 `0 B` 的旧文件（`Apply-Host-DNS.command`、`556/set-timezone.sh`）系历史中止残留。
   - **Music（`Music` + `itunescloudd`）**：`com.apple.itunescloudd` 已在 `p1-2-v36` 恢复，`Music` 与 `itunescloudd` 均已挂载 `media store hooks (9)`、`reverse push disabled (2)` 与 `mescal:9`（实机验证 `sapd` 签出 `47 -> 501 B` / `20 -> 501 B`）。仍剩：`[FPPC] prewarmSAP`（`ICError -7500`，走 `iTunesCloud` 自有 `ICFPSAPContext` 而非 `AMSMescal`/`SSVFairPlaySAPSession`）、`SonicKit.FairPlay.Error.failedToObtainHardwareInfo (2)`（Android 无 `fairplayd` 结构边界）、`itunescloudd` `Received invalid token response` → `ICError -7402/-7901`（缺 `X-Token`/`kbsync` 注入）、storefront 差异（`itunescloudd` `sf=143463-45,29` vs `Music` `sf=143463-45,13`），以及 `ServerObjectDatabases` / `PlaybackEventStreams` 父目录缺失（`errno 2`）。
   - **Find My（`FindMy` + `findmydeviced` + `findmylocated` + `searchpartyd`）**：`findmydeviced` 已命中 `fm_nsurl`（`aniOk=1 applied=1`，20 次）并在 `p113-fmip.icloud.com` 取得 `HTTP 200`（Activation Lock `FMDRequestIdentityV5` 返回预期的 `-42899/-45017` AbsinthV3/ADI 边界）；`findmylocated` 虽然已挂载 hooks（`kc:4,aa:10,ak_apc:15,ak_req:5`），但未触发 `fm_nsurl`，`p113-fmfmobile.icloud.com:443/fmipservice/fmpeopleservice/initClient` 仍返回 `401`；`searchpartyd` 的 `postMetrics` 返回 `401`；AirTag / BLE 离线查找受硬件边界限制。
   - **Watch（`Bridge`）**：无 BLE 链路，已在 `tools/fwprep/launchd.go` 按预期禁用。
   - **APNs 唤醒追踪**：`p1-2-v36` 已保留 `LaunchEvents`，后续若出现推送后未及时唤醒，再继续排查 `cloudd` 的 `PDS -202 / cd:-400` 与未实现的 `EVFILT_VNODE (-4)`。
