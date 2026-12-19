# iDroid App Store / FairPlay / iCloud 移植补丁与完整复现指南

- **基准分支 (`upstream/main`)**：`dbfcdce1`（`https://github.com/tiann/iDroid`）
- **补丁分支 (`feat/icloud-appstore-port`)**：`ccb027b4`
- **打包内容**：
  - `icloud-appstore-port-base-dbfcdce1.patch`：完整补丁（已做敏感信息脱敏，不含任何个人 DSID、MAC、邮箱、密钥或凭证）。
  - `scripts/fairplay-relay-prepare.sh`、`scripts/fairplay-relay-swap.sh`：FairPlay arm64e 凭证中继脚本。
  - `docs/fairplay-credential-relay.md`、`docs/icloud-appstore-progress.md`：FairPlay 中继踩坑记录与移植进度文档。

---

## 一、当前能力与现状说明（必读）

| 模块 | 当前状态 | 说明 |
| --- | --- | --- |
| **App Store 登录与 2FA** | ✅ 已跑通 | 支持 Configurator 会话登录与 2FA（自动向受信任苹果设备推送登录请求，或在其他苹果设备「设置 → Apple 账户 → 登录与安全性 → 获取验证码」手动查看 6 位码）。 |
| **免费 App 领取授权 + 下载** | ✅ 已跑通 | 已购/已领 App 走 `DownloadDispatch_direct`；从未领过的免费 App 自动走 `MZFinance_cfgCs0` (`buyProduct` `STDQ`) 领授权后再下载。 |
| **免密直连下载** | ✅ 已跑通 | `cfg_sess` 持久化在本地；已有有效会话时，点免费 App「取得」会在第一轮自动免密接管，不再弹密码框。若 `passwordToken` 在服务端过期（`fail=2034`），会自动擦除旧会话并在下次请求放行密码框刷新。 |
| **FairPlay 应用解密** | ✅ 已跑通（需一次性导出 `.cred`） | 需先通过一次性的黑苹果/macOS `Music.app` + `unfairplay` 中继导出账号对应的 16 字节 `.cred` 凭证放到 `/private/var/hakios/fairplay/`；之后新下载的同 `kid` App 会由 `installd` 自动调用 `redwood_fpdec` 解密并直接运行，重启不失效。 |
| **付费 App** | ⚠️ 未验证 | 本补丁主要面向免费 App 与已购应用恢复。 |
| **iCloud 上传（CloudKit / `cloudd` / `bird`）** | ❌ 尚未完全跑通 | 代码中包含 `cloudd` Persona 规范化、HTTP/3 禁用与 Keychain 兼容层，但实机 iCloud Drive 上传与 `bird` Mach IPC 仍存在未解决的问题，暂不保证可用。 |
| **APNs 实时推送（`apsd`）** | ❌ 未完全跑通 | 代码支持加载 `/private/var/hakios_sapd/apns_identity.p12` 接管 `apsd` 身份，但无硬件 BAA/Albert 激活环境的设备默认收不到实时 APNs 推送（2FA 需依靠受信任苹果设备或手动获取验证码）。 |

---

## 二、需要准备的环境

### 1. 编译 iDroid APK 端
- Linux / macOS 开发机，或直接使用 Fork 仓库的 GitHub Actions `APK` workflow 自动编译。
- 本地编译需准备：Android NDK、Go、Rust（含 `aarch64-linux-android` 工具链用于 `tools/sapd`）、Xcode / iOS SDK（用于编译 `guest/store`）。

### 2. 提取 FairPlay `.cred` 凭证端（每个 Apple ID / `kid` 仅需一次）
- **一台临时关闭 SIP（`csrutil disable`）的 macOS 或黑苹果**：需能登录 `Music.app` 并执行「账户 → 授权 → 授权这台电脑」（提供 `CoreFP`、`fairplayd`、`storedownloadd`、`AMPLibraryAgent` 的 `arm64e` 切片以及 `lldb`/Python 硬件断点环境）。
- **iPhoneOS SDK**（例如 `iPhoneOS27.2.sdk`，脚本中会自动处理 `.tbd` 里的 `arm64e.x1-ios` 架构兼容问题）。
- **Go 环境（Windows / Linux / macOS 均可）**：用于运行 `unfairplay` 从 `SC Info.sidb` 解出 16 字节 `.cred` 凭证。
- **Android 手机端**：开启 `adb` 调试，已安装本补丁编译出的 `dev.idroid.panel` APK，且已在 App Store 登录过一次账号（用于确认你自己的 `DSID` 并下载至少一个 App 拿到 `.sinf` 样本）。

---

## 三、应用 Patch 并编译 APK

```sh
# 1. 拉取官方上游 main 并切出新分支
git remote add upstream https://github.com/tiann/iDroid.git 2>/dev/null || true
git fetch upstream
git checkout -b feat/icloud-appstore-port upstream/main

# 2. 校验并应用补丁
git apply --stat icloud-appstore-port-base-dbfcdce1.patch
git apply --check icloud-appstore-port-base-dbfcdce1.patch
git apply --3way icloud-appstore-port-base-dbfcdce1.patch

# 3. 带 DCO 签名提交（如需提 PR）
git add -A
git commit -s -m "feat: port iCloud, standalone APNs, and App Store FairPlay support"
git push -u origin feat/icloud-appstore-port
```

推送到你自己的 GitHub 仓库后，直接在 Actions 里等待 `APK` workflow 编译完成，下载产物解压并用 `adb install -r idroid.apk` 安装到手机。

---

## 四、App Store 首次登录与免密使用

1. 打开 iDroid 应用设置，确认已启用 Store / `sapd` / `anisette` 相关开关并启动 iOS。
2. 在 App Store 搜索任意免费应用点「取得」：
   - **首次使用**：会弹出系统密码框，输入 Apple ID 密码后，后台 `redwood_anisetted` 会自动向你的其他受信任苹果设备推送「Apple ID 登录请求」（点击「允许」拿到 6 位数字），并在 iDroid 弹出 2FA 输入框填入确认。
   - **之后使用**：`cfg_sess` 已持久化在本地，再点任何免费应用「取得」时，会在第一轮直接免密接管，**不再弹密码框和 2FA**，直接开始下载。
   - **注意**：此时新下载的加密应用若还没部署 FairPlay `.cred` 凭证，点开会因为页未解密而闪退（`signal 11` 或 `mremap_encrypted() => -1`），继续完成第五步即可解决。

---

## 五、FairPlay 凭证一次性提取步骤（解决新下载应用闪退）

完整细节与原理见包内 `docs/fairplay-credential-relay.md`，以下为可复现主流程（以下命令中的 `<YOUR_DSID>`、`<YOUR_MAC_12HEX>` 请替换为你自己的账号 DSID 与 12 位 MAC）：

### 第 1 步（macOS / 黑苹果）：抽切片并编译中继组件
可直接使用随包附带的 `scripts/fairplay-relay-prepare.sh`：
```zsh
# 1. 从本机抽取 arm64e 切片到 /tmp/vm_slices（需要关闭 SIP 或可读系统缓存/二进制）
# 2. 准备 iPhoneOS27.2.sdk 到 /tmp/sdks/iPhoneOS27.2.sdk
# 3. 运行准备脚本（已内置修复 .tbd 中 arm64e.x1-ios 与 -Wl,-reexport_framework 链接报错）
bash scripts/fairplay-relay-prepare.sh \
  --slices-dir /tmp/vm_slices \
  --sdk /tmp/sdks/iPhoneOS27.2.sdk \
  --out-dir /tmp/fp_out
```
打包产物传给手机：
```zsh
COPYFILE_DISABLE=1 tar -C /tmp/fp_out -cf /tmp/fp_out.tar .
```

### 第 2 步（电脑 → 手机）：运行 `e2e_arm64e_wait` 生成 `kb_tx2.bin`
> ⚠️ **路径陷阱**：`ikernel` 挂载在 `files/root` 下，guest 看到的 `/tmp/fp_test` 对应宿主路径是 `files/root/private/var/tmp/fp_test`（**不是** `files/root/private/tmp/fp_test`）。

```powershell
# 创建目录并解包 /tmp/fp_out.tar 到 files/root/private/var/tmp/fp_test
adb shell "run-as dev.idroid.panel mkdir -p files/root/private/var/tmp/fp_test/CoreFP.framework/Versions/A/Resources 'files/root/private/var/tmp/fp_test/arm64e_enroll/SC Info' files/dev/fp_run"
cmd /c "adb exec-in run-as dev.idroid.panel tar -C files/root/private/var/tmp/fp_test -xf - < fp_out.tar"
adb shell "run-as dev.idroid.panel cp files/root/private/var/tmp/fp_test/CoreFP_ios.dylib files/root/private/var/tmp/fp_test/CoreFP.framework/Versions/A/CoreFP"
adb shell "run-as dev.idroid.panel cp files/root/private/var/tmp/fp_test/CoreFP.icxs files/root/private/var/tmp/fp_test/CoreFP.framework/Versions/A/Resources/CoreFP.icxs"
adb shell "run-as dev.idroid.panel chmod 755 files/root/private/var/tmp/fp_test/e2e_arm64e_wait"

# 在终端 A 启动等待进程（看到 READY_FOR_KEYBAG 后保持运行不要关）
$apkPath = ((adb shell "pm path dev.idroid.panel" | Select-Object -First 1).Trim()) -replace '^package:',''
$ik = ($apkPath -replace '/base\.apk$','') + '/lib/arm64/libikernel.so'
adb shell "run-as dev.idroid.panel $ik --root files/root --scratch files/dev/fp_run --panel-port 0 -e DYLD_INSERT_LIBRARIES=/tmp/fp_test/libinproc_fpd.dylib -e FP_FPSD_ROOT=/tmp/fp_test/arm64e_enroll -e FP_MAC_HEX=<YOUR_MAC_12HEX> -e FP_DSID=<YOUR_DSID> /tmp/fp_test/e2e_arm64e_wait"
```
在另一个终端拉出 `kb_tx2.bin` 并传到 macOS 的 `/tmp/fpd_test/nx_kb_tx2.bin`。

### 第 3 步（macOS / 黑苹果）：拦截 `Music.app` 授权交换 `server_div.bin` / `server_kb.bin`
使用 `scripts/fairplay-relay-swap.sh`（需 `sudo` 权限附加 `Music.app`）：
```zsh
bash scripts/fairplay-relay-swap.sh --kbsync /tmp/fpd_test/nx_kb_tx2.bin --out-dir /tmp/fpd_test/captured_swap
```
脚本就绪后，在 macOS 的 `Music.app` 菜单点「账户 → 授权 → 授权这台电脑」并完成登录，等待终端打印 `DETACHED cleanly.`。

### 第 4 步（手机端导入 keybag 并用 `unfairplay` 解出 `.cred`）
1. 把 `/tmp/fpd_test/captured_swap/server_div.bin` 与 `server_kb.bin` 放进手机 `files/root/private/var/tmp/fp_test/arm64e_enroll/`，然后创建触发文件：
   ```powershell
   adb shell "run-as dev.idroid.panel touch files/root/private/var/tmp/fp_test/arm64e_enroll/go.flag"
   ```
   终端 A 会打印 `FPImportDiversityBag rc=0`、`FPImportKeybag rc=0` 与 `WRITTEN SC Info.sidb`。
2. 从手机拉出 `SC Info.sidb` 和任意一个已下载 App 的 `.sinf`：
   ```powershell
   cmd /c "adb exec-out run-as dev.idroid.panel cat ""files/root/private/var/tmp/fp_test/arm64e_enroll/SC Info/SC Info.sidb"" > sc_info.sidb"
   $sinf = (adb shell "run-as dev.idroid.panel find files/root/private/var/containers/Bundle/Application -maxdepth 4 -name '*.sinf'" | Select-Object -First 1).Trim()
   cmd /c "adb exec-out run-as dev.idroid.panel cat $sinf > app.sinf"
   ```
3. 使用 `unfairplay` + `probe_arm64e` 解出 16 字节凭证：
   - ⚠️ **踩坑提示**：确保 `internal/recovery/probe_export.go` 里遍历 `kid` 时包含目标 `.sinf` 里的 `keyID`（例如改为 `[]uint32{keyID, 1, 2, 3, 4}`，不要写死 `{1, 2}`，否则遇到 `kid=3` 会报 `0 hits`）。
   ```sh
   go run ./cmd/probe_arm64e --sinf app.sinf --sidb sc_info.sidb --mac <YOUR_MAC_12HEX> --out credential.bin
   ```
   输出会显示 `PASS! selector=<USER_8HEX>:<KID_8HEX> ...`。
4. 把 `credential.bin` 推入手机 `/private/var/hakios/fairplay/<USER_8HEX>_<KID_8HEX>.cred`（权限 `0600`），并执行一次全量解密：
   ```powershell
   cmd /c "adb exec-in run-as dev.idroid.panel tee files/root/private/var/hakios/fairplay/<USER_8HEX>_<KID_8HEX>.cred >NUL < credential.bin"
   adb shell "run-as dev.idroid.panel chmod 600 files/root/private/var/hakios/fairplay/<USER_8HEX>_<KID_8HEX>.cred"
   adb shell "run-as dev.idroid.panel $ik --root files/root --scratch files/dev/fp_run --panel-port 0 /usr/libexec/redwood_fpdec --scan-installed --json"
   ```
   看到 `"errors":0` 且 `binaries_decrypted > 0` 后即可直接打开 App！之后商店新下的同 `kid` App 都会自动解密。

---

## 六、常见踩坑与排查

1. **新下的 App 打开还是闪退，`redwood_fpdec.log` 里显示 `rc=1`**：
   - 运行 `redwood_fpdec --scan-installed --json`，如果看到 `"status":"unmatched_selector"`，说明你的账号服务端把新 App 的密钥版本号 `kid` 递增到了新值（例如老 App 是 `00000002`，新 App 是 `00000003`）。
   - 用新 App 的 `.sinf` 再跑一次上面的中继补导出 `<USER_8HEX>_00000003.cred` 即可，旧的 `.cred` 与新的 `.cred` 共存，重启不失效。
2. **新免费 App 点「取得」报错 `fail=2034` 并重新弹密码框**：
   - 说明本地持久化的 `cfg_sess` 里 `passwordToken` 已在服务端过期。代码会自动擦除过期会话，再点一次「取得」输入密码刷新即可。
3. **常用日志排查命令**：
   ```powershell
   adb shell "run-as dev.idroid.panel tail -n 80 files/root/private/var/tmp/store_console.log"
   adb shell "run-as dev.idroid.panel cat files/root/private/var/log/redwood_fpdec.log"
   adb shell "run-as dev.idroid.panel tail -n 120 files/ikernel.log"
   ```
