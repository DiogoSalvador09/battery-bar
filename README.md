<div align="center">

<img src="docs/banner.png" alt="Battery Bar: earbuds at 100%, a headset at 82%, a charging mouse at 54%, a controller at 35% and a keyboard at 12% in the Windows taskbar">

<a href="https://github.com/DiogoSalvador09/battery-bar/releases/latest/download/battery-bar-windows-x64.exe"><img src="docs/download.png" height="48" alt="Download for Windows"></a>

Free and open source. No account, no brand software needed.

[![Latest release](https://img.shields.io/github/v/release/DiogoSalvador09/battery-bar?style=flat-square&color=E0254A&label=release)](https://github.com/DiogoSalvador09/battery-bar/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-2b2b2b?style=flat-square)](LICENSE)
[![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-2b2b2b?style=flat-square)](#install)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-2b2b2b?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)

</div>

## What it does

- **Finds your devices by itself.** Turn one on and it shows up. Nothing to set up.
- **Stays out of the way.** The batteries sit in the taskbar, in the `^` next to the clock, or hidden. Right-click to choose.
- **Shows what is low.** At 15% a battery turns red. You can change the level or turn on a notification. A blue bolt means charging.
- **Looks how you want.** Icon, number or both, three sizes, nine colours, and an icon you pick for each device.
- **Small and private.** One small program that uses about 1 MB of memory. It never uses the internet.

<div align="center">
<img src="docs/states.png" width="830" alt="Four states: normal, charging, low and asleep">
</div>

## Install

1. Download [`battery-bar-windows-x64.exe`](https://github.com/DiogoSalvador09/battery-bar/releases/latest/download/battery-bar-windows-x64.exe).
2. Run it.

It installs for your user only, without administrator rights, and starts with Windows. To update, download the new version and run it. To remove it, use Windows **Settings › Apps › Installed apps**.

**"Windows protected your PC"?** Battery Bar is not code-signed, so SmartScreen may show this the first time. Click **More info**, then **Run anyway**. Every release is built from this repository by [GitHub Actions](.github/workflows/release.yml) and has a `.sha256` file to check your download against.

## Use

| To | Do this |
|---|---|
| Move it into the `^`, or hide it | Right-click the batteries |
| Bring it back | Open **Battery Bar** from the Start menu |
| Change how it looks | Right-click › **Settings** |

<div align="center">
<img src="docs/settings.png" width="460" alt="Settings: where the batteries sit, icon or number, size, spacing and colour">
</div>

## Supported devices

Tested on a real device so far: the Logitech PRO X2 SUPERSTRIKE mouse. The others should work, but nobody has confirmed them yet.

| Brand | Devices |
|---|---|
| **Logitech** | Most wireless mice, keyboards and headsets, by receiver, cable or Bluetooth |
| **Bluetooth, any brand** | Everything that shows a battery level in Windows Bluetooth settings |
| **PlayStation** | DualSense, DualSense Edge, DualShock 4 |
| **Xbox** | Controllers on the Xbox wireless adapter. Shows Full, Mid, Low or Empty, not a number |
| **Razer** | About 80 mice and keyboards, from Naga Epic to Viper V4 Pro |
| **SteelSeries** | Headsets: Arctis 1 Wireless, 7, 7+, 9, Nova 3P/3X, 5, 7 and Nova Pro Wireless, Arctis Pro (2019 and GameDAC, not the Pro Wireless)<br>Mice: Aerox, Prime and Rival 3 wireless |
| **Corsair** | Headsets: VOID, VOID v2, HS70, HS80 MAX, Virtuoso XT, SE and MAX<br>Mice and keyboards: K57, Ironclaw, Harpoon and Dark Core RGB Pro wireless |
| **HyperX** | Cloud II Wireless, Cloud III S Wireless, Cloud Alpha Wireless |

Does yours work? Please [open an issue](https://github.com/DiogoSalvador09/battery-bar/issues) either way, with its name and the output of this command. Take out any personal names first.

```powershell
& "$env:LOCALAPPDATA\Programs\BatteryBar\battery-bar.exe" --list | Out-String
```

<details>
<summary><b>Good to know</b></summary>
<br>

- Logitech devices need to speak HID++ 2.0, on a LIGHTSPEED, Unifying or Bolt receiver, by cable or Bluetooth. Of the headsets with their own protocol, only the PRO X 2 LIGHTSPEED is supported.
- Corsair's SLIPSTREAM receiver is supported with USB id 1BA6.
- **Refresh now** also forgets devices that are asleep. They come back when you use them.
- Logitech devices (except the PRO X 2 LIGHTSPEED headset) and Razer devices keep their last level while they sleep or are turned off, until the receiver is unplugged or you click **Refresh now**. It fades after 30 minutes. Other devices disappear until they wake up.
- PlayStation controllers on Bluetooth only send their battery level in an extended mode, which Steam and many games turn on. Battery Bar can do it too, with a switch in settings. It is off at first, because some older games may then not read the controller until you turn it off and on again. By cable it always works.
- It sits on the main taskbar, at the bottom or top of the screen, and hides while something is fullscreen.
- Devices on a cable with no battery are not shown.
- Windows decides whether a new tray icon goes inside the `^`. You can drag it in or out.

</details>

<details>
<summary><b>Build from source</b></summary>
<br>

You need [Rust](https://rustup.rs) (stable) and the [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/) with the **Desktop development with C++** workload.

```powershell
git clone https://github.com/DiogoSalvador09/battery-bar.git
cd battery-bar
cargo build --release
```

A build run from `target\` stays where it is instead of installing itself. `--list` prints the devices found. `cargo run --features shots -- --shots <folder>` renders every state to PNG files. To add a device, see `src/devices`.

</details>

## Privacy

Battery Bar only asks devices for their battery level, name and type. It sends nothing anywhere. Settings are kept in `%LOCALAPPDATA%\battery-bar`.

## Credits

The device protocols were worked out by [HeadsetControl](https://github.com/Sapd/HeadsetControl), [OpenRazer](https://github.com/openrazer/openrazer), [rivalcfg](https://github.com/flozz/rivalcfg), [ckb-next](https://github.com/ckb-next/ckb-next), [Solaar](https://github.com/pwr-Solaar/Solaar) and the Linux kernel. Battery Bar uses what they documented, with its own code. Licences of the libraries inside: [THIRD-PARTY.txt](THIRD-PARTY.txt).

Not affiliated with any of the brands above. [MIT licensed](LICENSE).
