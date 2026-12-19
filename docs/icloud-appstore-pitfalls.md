<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# iCloud / APNs / App Store / FairPlay 移植踩坑汇总

本文档汇总 `feat/icloud-appstore-port` 分支（基准 `upstream/main` `4dd8a9ad`，截至 `a9925f21`）在无 SEP 的 Android / iDroid 上打通 **App Store、FairPlay 自动解密、APNs 独立推送、iCloud Photos、iCloud Drive（Files）** 过程中踩过的所有关键坑、根因与已验证修复。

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
| 7 | `idroid-inject.conf` 合并或重打包后漏掉进程 | 列表遗漏导致 `dasd`/`assetsd`/`ckdiscretionaryd`/FileProvider 未被注入 | 恢复并核对 `guest/store/idroid-inject.conf`（`f4fcb0ac` / `4f2e2509`） |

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
4. **`tools/fwprep/launchd.go` 裁剪掉了 `LaunchEvents`**：旧版本会剥离系统守护进程的 `LaunchEvents`，导致 APNs 收到推送也无法按需唤醒 Drive 守护进程；`4f2e2509` 已为 `weatherd` / `bird` / `cloudd` / `fileproviderd` / `ckdiscretionaryd` / `nsurlsessiond` / `identityservicesd` 保留 `LaunchEvents`。**注意：已有设备 rootfs 需重新跑 `fwprep` 裁剪 `launchd.plist` 才能生效。**
5. **旧 `apns_token.txt` 干扰**：切到原生独立 `apns_identity.p12` 后务必删除静态 `apns_token.txt`，避免 `akd` 继续读旧值。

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
| 6 | **Files 列表可见文件，但点开下载提示“无法下载，你的设备未能连接服务器”（`NSCocoaErrorDomain:4355` → `NSFileProviderErrorDomain:-1004`）** | 对设备 `dyld_shared_cache` 反汇编 `iCloudDriveCore` 实锤：`-[BRCFileProvidingRequestOperation _provideDocument:]` 调 `startDownloadInTask:` 返回 `NO`、`isCancelled` 返回 `NO` 后，调用 **`[[BRCSystemResourcesManager manager] isNetworkReachable]`** 返回 `NO`，直接抛裸 `NSError(NSCocoaErrorDomain, 4355, nil)`（与 `Preferences` 中 `AKNetworkObserver.isNetworkReachable` 同源） | 共享并加固 [`rw_probe_os_reachable`](../guest/store/inject_store26.m#L23545-L23648)（`SCNetworkReachability` + `nw_path_evaluator` 实时探测、2s 缓存、`nw_release`→`os_release`→`objc_release` 回退、`nw_path_evaluator_cancel`），hook `-[BRCSystemResourcesManager isNetworkReachable]`（含延迟加载 `add_image` 回调），仅在原返回 `NO` 且实时可达时翻转为 `YES`（`a9925f21`，待 CI 新包实机验证） |

### 容易误导排查的“噪音 / 陈旧残留”
以下日志/文件已逐一排除，不要被带偏：
- `bird` 的 `SqliteErrorDomain:12`（`item not found` / `no result found`）：`libprequelite` 常规空查询；
- `cloudd` 的 `CKInternalErrorDomain:1050/2036`、`5006/5007 Manatee`（非 ADP/无 SEP 预期）；
- `bird` 的 `FP -2001/-2014`（查询 `iCloudDriveFileProviderManaged` 托管域，正常不存在）；
- `csops_audittoken` `errno 0x22`（`ERANGE`）：正常两步缓冲探测尺寸；
- `fcntl(fd, 0x5a)`：SQLite `F_OFD_SETLK`（返回 `0`）；
- `CloudDocs/account_session_open_error_info`、`corrupted_db_info`：早期（修复 `da98e799`/`1e09ad89` 前）留下的陈旧时间戳文件。

---

## 六、内核、构建、CI 与调试工具链踩坑

1. **`EVFILT_MACHPORT` trailer 越界与 `kCore` 守护**：`kevent.cpp` 原硬编码 `got + 68`，应使用 `ipc::trailer_size(opts)` 并做边界检查；将 `nsurlsessiond` / `identityservicesd` 加入 `kCore`（`9ab8a0c0`）。
2. **`pthread_create` interpose 坑**：不能修改调用方的 `const pthread_attr_t *`，也不能对 Darwin 浅拷贝的 `pthread_attr_t` 调 `pthread_attr_destroy`（`4f2e2509`）。
3. **诊断日志共享上限吞掉关键栈**：`appstore_diag.log` 共享 128 条上限，高频噪音会导致 `bird4355` 等关键调用栈被吞；已为 `bird4355`（3 条）/ `birdsql12`（2 条）独立配额（`4f2e2509`）。
4. **`inject_store26.m` 编译环境与 CI**：该文件依赖 `-fobjc-arc` 与 iOS SDK，仅在 macOS Xcode runner 编译，推送前需格外人工核对前向声明、符号、格式串与头文件。GitHub macOS Xcode 27.2 runner 的 `actool` 偶发 `AssetCatalogAgent` `nil` 崩溃（与代码无关，见 `50524057049`）。
5. **`nw_release` 在 `-fobjc-arc` 下可能未导出**：用 `dlsym(RTLD_DEFAULT, "nw_release")` 失败时需回退到 `os_release` / `objc_release`，否则会静默跳过 `nw_path` 探测（`a9925f21`）。
6. **`tools/fwprep` 已知单测差异**：`tools/fwprep/data_test.go` 存在历史参数数量不匹配；`tests/host/xattrtest.cpp` 有既有的 `O_SYMLINK` 差异；Linux 容器内 `clang++ -fsanitize=address,undefined` 缺 `libclang_rt.asan`，运行 `storetest` 请改用 `g++ -fsanitize=address,undefined`。
7. **Android / toybox 与 Windows PowerShell 坑**：
   - toybox `grep` 不支持 `a\|b`，需用 `grep -E 'a|b'`（日志加 `-a`）；toybox `find` 不支持 `-ls`，`getfattr` 不支持 `-e`，`dd` 需把 `2>/dev/null` 放进 `sh -c`。
   - PowerShell 下 `cmd /c` 不会正确转义单引号 `'...'`，拉取含空格路径的二进制文件建议用 Python `subprocess.run`；`python3.bat` 拒绝多行 `-c`，需写 `.py` 文件执行。
   - PowerShell 不要把 `Select-String -Context` 的输出直接再管道进 `Select-String -NotMatch`（会丢失匹配上下文格式）。
   - `files/ikernel.args` 按行读取 `argv`，标志与值必须分行写，测完务必 `rm -f files/ikernel.args` 恢复性能。
   - app 用户扫全 `/proc` 很慢（约 8 秒），始终先用 `ps -o pid= -u $(id -u)` 过滤。

---

## 七、当前待验证与收尾事项

1. **验证 `a9925f21` 实机效果**：装包后在 Files 点击 `Apply-Host-DNS.command` / `327F750F-...jpeg`，确认下载成功、文件非零、`SF_DATALESS` 清除且可正常预览。
2. **验证实时推送唤醒**：对旧设备 rootfs 重新执行 `fwprep` 裁剪 `launchd.plist`（携带 `LaunchEvents`），确认 APNs 到达后 Drive 可自动唤醒；若仍卡住，再排查 `cloudd` 的 `PDS -202 / cd:-400` 与内核未实现的 `EVFILT_VNODE (-4)`。
3. **清理临时诊断日志**：下载与同步验证通过后，移除 `kernel/ipc.cpp` 中的 `fp_ql_logs`、`kernel/bsd_fs.cpp` 中的 `wharf kTrap` 日志、以及 `guest/store/inject_store26.m` 中的 `bird4355` / `birdsql12` 回溯日志。
