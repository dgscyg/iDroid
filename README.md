<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# iDroid App Store / FairPlay / iCloud / APNs 移植补丁与完整复现指南

- **基准分支 (`upstream/main`)**：`4dd8a9ad`（`https://github.com/tiann/iDroid`）
- **补丁分支 (`feat/icloud-appstore-port`)**：`528d4270`（功能修复截至 `a9925f21`，文档/APNs 脚本更新至 `528d4270`）
- **打包内容**：
  - `icloud-appstore-port-base-4dd8a9ad.patch`：完整补丁（已核验无二进制与个人秘密，可直接 `git apply --check` 于 `4dd8a9ad`）。
  - `icloud-appstore-port-patch-4dd8a9ad.zip`：包含本指南、补丁、全部文档与辅助脚本的压缩包。
  - `scripts/apns/mint_macos_apns_identity.sh`、`scripts/apns/macos_apns_mint.m`：独立 APNs 推送证书（`apns_identity.p12`）一次性签发脚本（MPL-2.0，适配自 `GIT-LINCC/nx789j-hakios-ios26`）。
  - `scripts/fairplay-relay-prepare.sh`、`scripts/fairplay-relay-swap.sh`：FairPlay arm64e 凭证中继脚本。
  - `docs/apns-setup.md`：APNs 证书签发、导入、验证与 iCloud 同步前置说明。
  - `docs/icloud-appstore-pitfalls.md`：全链路踩坑点与排查汇总（App Store / FairPlay / APNs / iCloud Photos / iCloud Drive / 内核与工具链）。
  - `docs/fairplay-credential-relay.md`：FairPlay 中继踩坑记录与完整步骤。
  - `docs/icloud-appstore-progress.md`：各阶段排查进度与最新状态表。

---

## 一、当前能力与现状说明（必读）

| 模块 | 当前状态 | 说明 |
| --- | --- | --- |
| **App Store 登录 / 2FA / 条款** | ✅ 已验证 | 支持 Configurator 会话登录与 2FA（`f4fcb0ac`）。 |
| **App Store 列表图标 / 横幅（`.heic`）** | ✅ 已验证 | 修复 `ipc` 默认 `qlimit=5` 上报与 RMW 缩容，图标/横幅正常加载（`06a72a0f`、`9ab8a0c0`）。 |
| **App Store 取得应用双弹密码框** | ✅ 已实机验证 | 将无 `x-responding-instance`（`ri=0`）的 HTTP `500/502/504` 纳入 commerce shield 诱饵并重试瞬时 SAP cert/setup 错误，免除二次密码框（`fd8a6989`、`4b996305`、`fd0be723`）。 |
| **免密直连下载** | ✅ 已验证 | `cfg_sess` 持久化在本地；有效会话下第一轮直接免密接管免费 App，遇到 `fail=2034` 自动擦除刷新（付费 `2019` 不误清）。 |
| **FairPlay 应用自动解密** | ✅ 已验证（需一次性导出 `.cred`） | 一次性通过 macOS `Music.app` + `unfairplay` 中继导出 16 字节 `.cred` 放到 `/private/var/hakios/fairplay/` 后，新下载同 `kid` App 自动解密运行，重启不失效。 |
| **APNs 独立推送（`apsd`）** | ✅ 已连通 | 导入专属 `apns_identity.p12` 后，原生 `apsd` 脱离电脑独立长连 `*-courier2.push.apple.com:5223`（`status: 1`）。**iCloud 实时同步、2FA 弹窗、第三方通知均依赖此项。** |
| **iCloud Photos 同步** | ✅ 已验证 | 恢复 `nebulad` 并放行 `dasd` / `BGSystemTaskScheduler` / CoreDuet 对 `cloudphotod`、`photolibraryd`、`assetsd` 的同步拦截（`d223a8e5`、`66aa4872`）。 |
| **iCloud Drive 占位符同步（文件夹 + 文件）** | ✅ 已实机验证 | 修复 Persona `AUTO_REDEEM`、APFS dataless `cmpfs` ioctls、`st_blocks=0`、`GET_DIR_STATS -> ENOTDIR`、`O_TRUNC` 清 dataless、`rename` 刷 inode 缓存（`da98e799`、`1e09ad89`、`a479b8d8`）；文件与文件夹占位符均落地，`wharf/propagate` 与 `wharf/delete` 清空。 |
| **iCloud Drive 文件内容下载（`bird` `4355` → `-1004`）** | 🔄 修复已推送待实机验证 | 实锤 `-[BRCFileProvidingRequestOperation _provideDocument:]` 因 `BRCSystemResourcesManager.isNetworkReachable` 返回 `NO` 而报错 `4355`；`a9925f21` 已接入实时 `SCNetworkReachability` + `nw_path` 探测（含 2s 缓存与延迟加载回调），待 CI 新包实机验证。 |
| **iCloud Drive 实时推送唤醒（`LaunchEvents`）** | 🔄 已提交待重跑 `fwprep` 验证 | `4f2e2509` 已在 `tools/fwprep/launchd.go` 为 `bird`/`cloudd`/`fileproviderd`/`ckdiscretionaryd`/`nsurlsessiond`/`identityservicesd`/`weatherd` 保留 `LaunchEvents`；**旧设备 rootfs 需重跑 `fwprep` 裁剪 `launchd.plist` 才能生效。** |

---

## 二、需要准备的环境

1. **编译 iDroid APK 端**：
   - 推荐直接推送到你的 Fork 仓库，用 GitHub Actions `APK` workflow 自动编译。
   - 本地编译需：Android NDK、Go、Rust（含 `aarch64-linux-android`）、Xcode / iOS SDK（`inject_store26.m` 仅在 macOS 编译）。
2. **APNs 独立推送身份签发（强烈建议，iCloud 实时同步与 2FA 弹窗前置）**：
   - 一台可联网、临时关闭 SIP（`csrutil status` 为 `disabled`）的 macOS 虚拟机或旧 Mac（Intel `x86_64` 或 Apple Silicon 均可），已装 Xcode Command Line Tools。
   - 详见 [docs/apns-setup.md](docs/apns-setup.md)。
3. **FairPlay `.cred` 凭证提取（每个 Apple ID / `kid` 仅需一次）**：
   - 一台临时关闭 SIP 的 Intel macOS 15 虚拟机或旧 Mac（登录同一 Apple ID 的 `Music.app`）+ `iPhoneOS27.2.sdk` + Go 环境（运行 `unfairplay`）。
   - 详见 [docs/fairplay-credential-relay.md](docs/fairplay-credential-relay.md)。

---

## 三、应用 Patch 并编译 APK

```sh
# 1. 拉取官方上游 main 并切出新分支（基准 4dd8a9ad）
git remote add upstream https://github.com/tiann/iDroid.git 2>/dev/null || true
git fetch upstream
git checkout -b feat/icloud-appstore-port 4dd8a9ad

# 2. 校验并应用补丁
git apply --stat icloud-appstore-port-base-4dd8a9ad.patch
git apply --check icloud-appstore-port-base-4dd8a9ad.patch
git apply --3way icloud-appstore-port-base-4dd8a9ad.patch

# 3. 带 DCO 签名提交并推送触发 GitHub Actions 编译 APK
git add -A
git commit -s -m "feat: port iCloud, standalone APNs, and App Store FairPlay support"
git push -u origin feat/icloud-appstore-port
```

下载 Actions `APK` workflow 产物后执行 `adb install -r idroid.apk`。

---

## 四、配置 APNs 独立推送（iCloud 同步必看）

由于 **iCloud Photos / iCloud Drive 实时同步、受信任设备 2FA 弹窗与 App 通知横幅均依赖 APNs `courier.push.apple.com:5223` 长连接**，建议先完成此步（详细说明与排障见 [docs/apns-setup.md](docs/apns-setup.md)）：

1. **在已关 SIP 的 macOS 一次性签发专属 `apns_identity.p12`**（不触碰宿主机 `/Library/Keychains/apsd.keychain`）：
   ```bash
   chmod +x scripts/apns/mint_macos_apns_identity.sh
   ./scripts/apns/mint_macos_apns_identity.sh --out-dir "$HOME/.local/share/idroid-apns"
   ```
   签发完即可恢复 SIP 并关闭 macOS 虚拟机。
2. **导入到 iDroid**：
   - **推荐**：打开 **iDroid 设置 → Import APNs identity (.p12)** 选择文件，App 会自动原子写入主路径与沙箱回退路径并设 `0600`。
   - **或使用 `adb` + `tar`**（切勿用 `adb exec-in tee` 传二进制）：
     ```powershell
     & "$env:SystemRoot\System32\tar.exe" -C path\to\idroid-apns -cf apns_p12.tar apns_identity.p12
     ```
     ```powershell
     adb shell "run-as dev.idroid.panel mkdir -p files/root/private/var/hakios_sapd files/root/private/var/mobile/Library/ApplePushService"
     cmd /c "adb exec-in run-as dev.idroid.panel tar -C files/root/private/var/hakios_sapd -xf - < apns_p12.tar"
     cmd /c "adb exec-in run-as dev.idroid.panel tar -C files/root/private/var/mobile/Library/ApplePushService -xf - < apns_p12.tar"
     adb shell "run-as dev.idroid.panel chmod 600 files/root/private/var/hakios_sapd/apns_identity.p12 files/root/private/var/mobile/Library/ApplePushService/apns_identity.p12"
     ```
3. **清理旧静态 Token**（若曾导入过）：
   ```powershell
   adb shell "run-as dev.idroid.panel rm -f files/root/private/var/hakios_sapd/apns_token.txt"
   ```
4. **旧设备 rootfs 提醒**：本补丁中 `tools/fwprep/launchd.go` 为 Drive 相关守护进程保留了 `LaunchEvents`；如果你使用的是旧版 rootfs，需要重新执行一次新版 `fwprep` 裁剪 `launchd.plist`，APNs 推送才能按需唤醒 `bird` / `cloudd` / `fileproviderd` / `ckdiscretionaryd`。

---

## 五、App Store 登录与 FairPlay 凭证提取

1. 启用 Store / `sapd` / `anisette` 相关设置并启动 iOS；在 App Store 搜索免费应用点「取得」，首次输入密码并填入 2FA 验证码即可开始下载。后续免费应用在会话有效期内免密直连下载。
2. 解决新下载应用闪退（`cryptid=1`）：按 [docs/fairplay-credential-relay.md](docs/fairplay-credential-relay.md) 使用 `scripts/fairplay-relay-prepare.sh` + `scripts/fairplay-relay-swap.sh` + `unfairplay` 提取 16 字节 `.cred`，放入 `files/root/private/var/hakios/fairplay/<USER_8HEX>_<KID_8HEX>.cred`（`0600`）即可自动解密并持久化。

---

## 六、踩坑与排查速查

完整踩坑清单、根因分析与噪音日志排除请直接查阅 **[docs/icloud-appstore-pitfalls.md](docs/icloud-appstore-pitfalls.md)**，常用诊断命令：

```powershell
# 查看 APNs / bird / dasd / cloudd / 商店关键日志
adb shell "run-as dev.idroid.panel cat files/root/private/var/tmp/appstore_diag.log" | Select-String -Pattern 'loaded standalone P12|courier\.push\.apple\.com|BRCSystemResourcesManager|bird4355|4355|cfg_hop|cfg_auth' | Select-Object -Last 40
```

```powershell
# 查看 FairPlay 自动解密日志与商店控制台
adb shell "run-as dev.idroid.panel cat files/root/private/var/log/redwood_fpdec.log"
adb shell "run-as dev.idroid.panel tail -n 80 files/root/private/var/tmp/store_console.log"
```

```powershell
# 检查 iCloud Drive 本地目录与占位符大小
adb shell "run-as dev.idroid.panel ls -la 'files/root/private/var/mobile/Library/Mobile Documents/com~apple~CloudDocs'"
```
