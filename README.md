<div align="center">

<img src="docs/icon.png" width="88" alt="">

# Battery Bar

**Shows the battery level of your wireless mouse, headset, keyboard and controller in the Windows taskbar.**

[![Latest release](https://img.shields.io/github/v/release/DiogoSalvador09/battery-bar?style=flat-square&color=111111&label=release)](https://github.com/DiogoSalvador09/battery-bar/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-111111?style=flat-square)](LICENSE)
[![Platform: Windows 10/11](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-111111?style=flat-square)](#install)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-111111?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)

<br>

<img src="docs/taskbar.png" width="720" alt="A mouse icon and 54% in the Windows taskbar, next to the tray icons and the clock">

<br><br>

### [Download Battery Bar for Windows](https://github.com/DiogoSalvador09/battery-bar/releases/latest)

Free and open source. One small file, no account, no brand software needed.

</div>

## What it does

- **Finds your devices by itself.** Nothing to set up. Turn a device on and it appears, turn it off and it goes away.
- **The icon is the gauge.** Each icon fills up to the battery level, with the number next to it.
- **Low batteries stand out.** At 15% or less (Low or Empty for Xbox) it turns red. While charging it shows a blue bolt.
- **Hover** for names and details. **Drag** it sideways if it covers something. **Right-click** for the menu.
- **Light.** One small program with no web view, using a few MB of memory.

<div align="center">
<img src="docs/strip.png" width="720" alt="Battery icons for a headset at 82%, a mouse at 54% and a controller at 35%, then the low, charging and asleep states">
<br><br>
<img src="docs/card.png" width="720" alt="The card shown on hover, with device names, battery levels and notes">
</div>

## Supported devices

| Brand | Devices | Tested |
|---|---|---|
| Logitech | Mice, keyboards and headsets that use HID++ 2.0, on LIGHTSPEED, Unifying and Bolt receivers, by cable or Bluetooth. PRO X 2 LIGHTSPEED headset | PRO X2 SUPERSTRIKE mouse |
| Any brand over Bluetooth | Everything that shows a battery level in Windows Bluetooth settings | Not yet |
| PlayStation | DualSense, DualSense Edge, DualShock 4. Over Bluetooth, see [Good to know](#good-to-know) | Not yet |
| Xbox | Controllers on the wireless adapter. Windows only tells Full, Mid, Low or Empty for these | Not yet |
| Razer | About 80 mouse and keyboard ids, from Naga Epic to Viper V4 Pro | Not yet |
| SteelSeries | Arctis 1 Wireless, 7, 7+, 9, Nova 3P/3X, 5, 7 and Nova Pro Wireless, Arctis Pro (2019 and GameDAC, not the Pro Wireless). Aerox, Prime and Rival 3 wireless mice | Not yet |
| Corsair | VOID, VOID v2, HS70, HS80 MAX, Virtuoso XT, SE and MAX. K57, Ironclaw, Harpoon and Dark Core RGB Pro wireless, and the SLIPSTREAM receiver with USB id 1BA6 | Not yet |
| HyperX | Cloud II Wireless, Cloud III S Wireless, Cloud Alpha Wireless | Not yet |

"Not yet" means the code follows the published protocol but nobody has confirmed it on the real device. If yours works, or does not, please [open an issue](https://github.com/DiogoSalvador09/battery-bar/issues) with its name and the output of:

```powershell
& "$env:LOCALAPPDATA\Programs\BatteryBar\battery-bar.exe" --list | Out-String
```

Bluetooth names can contain your own name, so check the output before you post it.

Devices on a cable with no battery are not shown.

## Install

1. Download [`battery-bar-windows-x64.exe`](https://github.com/DiogoSalvador09/battery-bar/releases/latest) from the latest release.
2. Run it.

It copies itself to `%LOCALAPPDATA%\Programs\BatteryBar` and starts with Windows (you can turn that off in the right-click menu). No administrator rights are needed. To update, download the new version and run it.

### "Windows protected your PC"

Battery Bar is not code-signed, so Windows SmartScreen may show a blue window the first time you run it. Click **More info**, then **Run anyway**. Every release is built from this repository by [GitHub Actions](.github/workflows/release.yml) and comes with a `.sha256` file so you can check your download.

## Good to know

- Logitech and Razer devices keep their last level while they sleep, and it fades after 30 minutes. Other devices disappear until they wake up.
- PlayStation controllers over Bluetooth only send their battery level in an extended mode, which Steam and many games turn on. To let Battery Bar turn it on too, right-click and choose **Read PlayStation controllers over Bluetooth**. It is off at first because games that use DirectInput may then not read the controller until you turn it off and on again. By cable it always works.
- It sits on the main taskbar, at the bottom or top of the screen. Taskbars on the left or right side are not supported.
- It hides while something is fullscreen.

## Privacy

Battery Bar never uses the network. It only asks devices for their battery level, name and type. Its settings are kept in `%LOCALAPPDATA%\battery-bar`, and starting with Windows in your own part of the registry.

## Uninstall

Open Windows **Settings › Apps › Installed apps**, find **Battery Bar** and choose **Uninstall**.

## Build from source

You need [Rust](https://rustup.rs) (stable) and the [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/) with the **Desktop development with C++** workload.

```powershell
git clone https://github.com/DiogoSalvador09/battery-bar.git
cd battery-bar
cargo build --release
```

A build run from `target\` stays where it is instead of installing itself. `--list` prints the devices found, and `--shots <folder>` renders every state to PNG files.

To add a device, see `src/devices`.

## Credits

The device protocols were worked out by these projects. Battery Bar uses what they documented, with its own code:
[HeadsetControl](https://github.com/Sapd/HeadsetControl), [OpenRazer](https://github.com/openrazer/openrazer), [rivalcfg](https://github.com/flozz/rivalcfg), [ckb-next](https://github.com/ckb-next/ckb-next), the Linux kernel and [Solaar](https://github.com/pwr-Solaar/Solaar).

Icons are from [Material Symbols](https://github.com/google/material-design-icons) (Apache 2.0) and [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons) (MIT), see [assets/icons](assets/icons).

Uses [resvg](https://github.com/linebender/resvg) and [windows-sys](https://github.com/microsoft/windows-rs). Not affiliated with any of the brands above.

## License

[MIT](LICENSE)
