<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# APNs 独立推送配置指南（iCloud 同步 / 实时推送 / 2FA 弹窗前置）

在没有 Apple Secure Enclave（SEP）和硬件 BAA 的 Android / iDroid 环境下，原生 `apsd` 默认无法拿到硬件推送身份证书，导致无法连接 `courier.push.apple.com:5223`、全机 `publicToken` 为空。

**为什么 iCloud 同步也需要 APNs？**
- iCloud 照片（`cloudphotod`）、iCloud 云盘（`bird` / `cloudd` / `fileproviderd`）、备忘录等 CloudKit 实时同步依赖 **APNs 推送唤醒 + `launchd` `LaunchEvents` 订阅**，才能在云端有变更时及时拉取，而不只是等待重启或定时轮询。
- Apple ID 登录时的受信任设备 2FA 验证码弹窗（`com.apple.ak.aps`）以及第三方 App（如 Bark）的系统通知横幅同样依赖原生 `apsd` 长连接。
- 只要一次性为 iDroid 签发一张专属的 1 年期 `apns_identity.p12`（**不触碰**宿主机 macOS 的 `/Library/Keychains/apsd.keychain`），签完即可关闭 macOS 虚拟机；iDroid 的 `apsd` 会脱离电脑独立长连苹果生产 `courier.push.apple.com:5223`。

> **安全红线**：严禁将 `apns_identity.p12`、`identity.der`、`activation-private.der`、`apns_identity.pass`、序列号、UDID 或完整 APNs Token 提交到 Git 或公开日志。

---

## 一、前提条件

- 一台可联网、已临时关闭 SIP（`csrutil status` 显示 `disabled`）的 macOS 虚拟机或旧 Mac（Intel `x86_64` 或 Apple Silicon 均可，推荐 macOS 15 Sequoia），已安装 Xcode Command Line Tools（`clang`、`lipo`、`codesign`、`openssl`、`shasum`）。
- 已安装包含本补丁分支（`feat/icloud-appstore-port`）的 iDroid APK（`dev.idroid.panel`）。
- 注意：对于**全新准备**的根文件系统，`tools/fwprep` 会自动创建 `hakios_sapd/adi`、`hakios/fairplay`、`mobile/Library/ApplePushService` 目录，并在 `launchd.plist` 中为 `bird` / `cloudd` / `fileproviderd` / `ckdiscretionaryd` / `nsurlsessiond` / `identityservicesd` / `weatherd` 保留 `LaunchEvents`；**如果是旧的设备 rootfs，需重新执行一次 `fwprep` 裁剪 `launchd.plist` 才能获得完整推送唤醒能力。**

---

## 二、第 1 步：在 macOS 一次性签发专属 `apns_identity.p12`

脚本位于 [scripts/apns/](../scripts/apns/)（适配自 `GIT-LINCC/nx789j-hakios-ios26`，MPL-2.0）：

```bash
chmod +x scripts/apns/mint_macos_apns_identity.sh
./scripts/apns/mint_macos_apns_identity.sh --out-dir "$HOME/.local/share/idroid-apns"
```

原理简述：
1. 复制 `/System/Library/PrivateFrameworks/ApplePushService.framework/apsd` 到 `/tmp` 隔离目录并 ad-hoc 重签；
2. 注入 `macos_apns_mint.m`（不运行 `apsd` 的 `main()`），创建带随机 128-bit 密码的临时钥匙串；
3. 仅对新生成的 RSA-1024 密钥对补上 `CSSM_KEYATTR_EXTRACTABLE`，触发 `-[APSCertificateProvisioner generateClientIdentity]`（使用 macOS `apsd` 内置 FairPlay 激活签名向 `albert.apple.com` 签发证书，满足 2026-09 起 `albert.apple.com` 的 `FairPlayCertChain` + `FairPlaySignature` 强制校验）；
4. 校验证书与私钥模数匹配后，用 iOS `SecPKCS12Import` 兼容参数（`PBE-SHA1-3DES` + `SHA-1 MAC`、默认空密码）导出 `apns_identity.p12`（`0600`），并自动清理临时目录和钥匙串。

预期输出（全程脱敏）：

```text
[apns-mint] SecKeyCreatePair(alg=42 size=1024 extractable=1) -> st=0 pub=1 priv=1
[apns-mint] Albert HTTP status=200
[apns-mint] PASS: modulus_match=YES mod_sha12=...
[apns-mint] issuer= /C=US/O=Apple Inc./OU=Apple iPhone/CN=Apple iPhone Device CA
[apns-mint] Saved (0600): .../apns_identity.p12 (~1693 B)
```

签发完成后，可立即恢复 macOS 的 SIP 并永久关闭虚拟机。

> 若需要给 `.p12` 加密码，可传入 `--p12-pass-file /secure/pass.txt`，并在手机端同目录放置 `0600` 权限的 `apns_identity.pass`。

---

## 三、第 2 步：导入 `apns_identity.p12` 到 iDroid

### 方式 A：通过 Android 设置界面导入（推荐）

将 `apns_identity.p12` 拷贝到手机存储，打开 **iDroid 设置 → Import APNs identity (.p12)** 选择文件。App 会自动原子写入两处路径并设为 `0600`：
- 主路径：`files/root/private/var/hakios_sapd/apns_identity.p12`
- 沙箱回退路径：`files/root/private/var/mobile/Library/ApplePushService/apns_identity.p12`

### 方式 B：通过 `adb` + `tar` 导入（PowerShell 安全写法）

> 不要用 `adb exec-in ... tee` 传二进制文件，可能因管道错误截断；统一使用 `tar` 传输。

```powershell
& "$env:SystemRoot\System32\tar.exe" -C path\to\idroid-apns -cf apns_p12.tar apns_identity.p12
```

```powershell
adb shell "run-as dev.idroid.panel mkdir -p files/root/private/var/hakios_sapd files/root/private/var/mobile/Library/ApplePushService"
cmd /c "adb exec-in run-as dev.idroid.panel tar -C files/root/private/var/hakios_sapd -xf - < apns_p12.tar"
cmd /c "adb exec-in run-as dev.idroid.panel tar -C files/root/private/var/mobile/Library/ApplePushService -xf - < apns_p12.tar"
adb shell "run-as dev.idroid.panel chmod 600 files/root/private/var/hakios_sapd/apns_identity.p12 files/root/private/var/mobile/Library/ApplePushService/apns_identity.p12"
```

如果之前手工放过旧的静态 `apns_token.txt`，务必清掉，让 `akd` 使用原生 `apsd` 实时下发的 Token：

```powershell
adb shell "run-as dev.idroid.panel rm -f files/root/private/var/hakios_sapd/apns_token.txt"
```

---

## 四、第 3 步：验证原生 `apsd` 长连接与推送

重启 iDroid 后检查 `appstore_diag.log`：

```powershell
adb shell "run-as dev.idroid.panel cat files/root/private/var/tmp/appstore_diag.log" | Select-String -Pattern '\[apsd\]|courier\.push\.apple\.com|loaded standalone P12|publicToken' | Select-Object -Last 30
```

正常应能看到：
- `redwood_store[apsd]: loaded standalone P12 identity (...)`
- `apsd` 成功建立到 `*-courier2.push.apple.com`（端口 `5223`）的连接且 `status: 1`

最快的端到端通知测试：在 App Store 安装开源 **Bark**，允许通知后若能生成推送链接，锁屏发送测试通知即可验证实时横幅到达。

---

## 五、常见踩坑与排查

| 现象 / 报错 | 原因 | 解决办法 |
| :--- | :--- | :--- |
| 没有 `redwood_store[apsd]` 日志 | `apsd` 未加入注入列表或未重启 | 检查 `guest/store/idroid-inject.conf` 是否包含 `apsd` 并重装新包后重启 |
| `standalone P12 unreadable (errno=13)` | 文件权限过宽（如 `0644` 被安全检查拒绝）或属主不对 | 设置 `chmod 0600` 并确认两处路径（含 `ApplePushService/` 回退路径）均已写入 |
| `SecPKCS12Import failed (status=-25293)` | 密码不匹配或使用了 OpenSSL 3 默认 AES/PBES2 封装 | 用 `mint_macos_apns_identity.sh` 默认参数（`-certpbe PBE-SHA1-3DES -keypbe PBE-SHA1-3DES -macalg sha1`）重新导出 |
| `DYLD_INSERT_LIBRARIES` 未生效 | macOS 虚拟机未关闭 SIP | 确认 `csrutil status` 为 `disabled` |
| `apsd` 能连上 `:5223`，但 iCloud Drive 变更不会实时唤醒 | ① 旧 rootfs 的 `launchd.plist` 被 `fwprep` 裁剪掉了 `LaunchEvents`；② `cloudd` 仍存在 `PDS -202 / cd:-400` 误差 | 对旧 rootfs 重新执行新版本 `fwprep` 保留 `LaunchEvents`；若仍不实时拉取，可结合重启观察 `bird`/`cloudd`/`fileproviderd` 日志 |
| `akd` 仍读取旧静态 Token | 残留 `/private/var/hakios_sapd/apns_token.txt` | 删除该文件后重启 |
