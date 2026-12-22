# HW Widget

**English** · [Русский](README.ru.md)

A small Windows 10/11 widget that shows how hot and how busy your PC is, and lets any AI agent read the same numbers.

<p>
  <img src="docs/widget-dark.png" width="300" alt="HW Widget, dark theme: CPU and GPU temperature, load, clocks and power, memory, disks, network, and the AI agent that is reading now">
  <img src="docs/widget-light.png" width="300" alt="HW Widget, light theme">
</p>

- **CPU:** temperature of the package and of the cores (more than six are shown as a range), load, clock, power, throttling (Intel only)
- **GPU, one or several:** temperature, load, clock, power, video memory, fan
- **Memory, disks, network, battery:** for disks the temperature and wear
- **AI agents:** the bottom line shows which agent is connected and who read the sensors last, for example *Claude Opus 5.6*

It stays on top of other windows or hides in the tray, follows the Windows theme and accent colour, speaks English or Russian, and uses about 0.1% of the CPU (7–10 ms per second on a 2014 processor with 4 cores and 8 threads).

## Install

You need Windows 10 version 1809 or newer, or Windows 11, on a 64-bit Intel or AMD processor (not Windows on Arm).

1. Download `HW-Widget-Setup-….exe` from [Releases](../../releases/latest).
2. Run it, choose the language and the folder.

The installer is not signed, so Windows SmartScreen will warn you: **More info → Run anyway**. The SHA-256 of every file is on the release page. If Smart App Control is turned on in Windows 11, there is no *Run anyway*: it blocks unsigned programs that Microsoft does not know, and HW Widget will not run on that PC.

**Why it asks for administrator rights.** Windows gives the CPU temperature only to administrators and only through a driver. The installer installs [PawnIO](https://pawnio.eu), a signed open-source driver that LibreHardwareMonitor and FanControl also use, and adds a Task Scheduler entry that starts the widget with the rights it needs, so Windows does not ask you every time. This works for the administrator account that ran the installer: on any other account the widget asks for permission or an administrator password when you want to see the CPU temperature.

**No administrator rights?** Open the folder with the installer, type `powershell` in the address bar, press Enter and run `.\HW-Widget-Setup-1.0.0.exe /CURRENTUSER` (with the version you have). Everything works except the temperature, power and throttling of the CPU; its load and clock are still shown. Update such a copy with the same switch.

## Use

- Drag the widget by any part of it.
- The pin keeps it on top of other windows, the dash hides it to the tray.
- A click on the tray icon shows or hides it. A right click on the icon or on the widget opens the menu: always on top, start with Windows, language, connect an AI agent, exit.
- **Disk wear.** An SSD shows its *life*: the percentage left, as the drive itself reports it, 100% being new. Hard disks do not report such a number, and some SSDs either do not or report nonsense: for these you see how many hours they have been running. If a disk has bad sectors or reports a problem itself, a warning appears under it.

## Connect an AI agent

**The easy way, for any agent that can run commands on this PC** (a chat in the browser cannot): right-click the widget → **Connect an AI agent**. That copies a short instruction. Paste it into the agent's chat, and it will know what to run.

**As an MCP server** (stdio, no arguments):

| Agent | How |
|---|---|
| Claude Code | `claude mcp add --scope user hw-widget "C:\Program Files\HW Widget\hw-mcp.exe"` |
| Codex | `codex mcp add hw-widget -- "C:\Program Files\HW Widget\hw-mcp.exe"` |
| Gemini CLI | `gemini mcp add -s user hw-widget "C:\Program Files\HW Widget\hw-mcp.exe"` |
| Antigravity CLI | `agy mcp add hw-widget "C:\Program Files\HW Widget\hw-mcp.exe"` |
| Claude Desktop, Cursor and others | add this to the agent's MCP config: |

```json
{ "mcpServers": { "hw-widget": { "command": "C:\\Program Files\\HW Widget\\hw-mcp.exe" } } }
```

With `/CURRENTUSER` the folder is `%LOCALAPPDATA%\Programs\HW Widget`. If you installed the widget there or in another folder, change the path; the menu item above always copies the right one. In JSON write every backslash twice, as above, and restart the agent after the change.

The server has one tool, `read_hardware`. Like the command below, it takes the readings straight from the widget's memory, not from a file. The server supports the 2026-07-28 protocol and the older ones that start with `initialize`.

**From the command line:**

```powershell
& "C:\Program Files\HW Widget\hw-read.exe" --agent "Claude Opus 5.6"
```

It takes the current readings straight from the widget's memory, with no file on the disk, and prints them as one line of JSON. If the widget is not running, the reason goes to stderr and the exit code is 1.

The name in the widget is what the agent says about itself: the MCP protocol does not carry the model name, so the tool asks for it. An agent that gives none is shown by the name of its program.

### What the agent gets

```json
{
  "unix_time": 1797942566,
  "cpu": { "name": "…", "package_c": 52, "cores_c": [49, 52, 50, 51], "load_pct": 37, "avg_mhz": 4400, "package_w": 64.2, "throttling": false },
  "gpus": [ { "name": "…", "asleep": false, "age_s": 0, "temp_c": 44, "load_pct": 3, "core_mhz": 1607, "power_w": 41, "vram_used_mb": 1229, "vram_total_mb": 8192 } ],
  "ram": { "used_mb": 10035, "total_mb": 16333 },
  "disks": [ { "name": "…", "temp_c": 35, "life_left_pct": 84, "power_on_hours": 2769, "bad_sectors": null, "failing": false, "busy_pct": 1.5, "read_mb_s": 0, "write_mb_s": 0.2 } ],
  "net": { "down_mbit_s": 1.2, "up_mbit_s": 0.3 },
  "battery": null,
  "recent": [ { "minutes": 1, "cpu_max_c": 58, "cpu_avg_load_pct": 41, "gpu_max_c": 45, "gpu_avg_load_pct": 4 }, … ],
  "recent_covers_s": 899
}
```

(Shortened.) `null` means there is no reading: the PC has no such sensor, or the device is asleep or idle and was left alone. The widget never shows a made-up zero. If the CPU temperature is missing, `cpu.source_note` says why, for example that the widget runs without administrator rights.

- `recent` covers the last 1, 5 and 15 minutes: an agent checks only now and then, and overheating happens between the checks. `recent_covers_s` tells how many seconds the widget has really measured, in case it was started a moment ago.
- `life_left_pct` is for SSDs, `bad_sectors` for hard disks. `failing` is the disk's own verdict: `true` means that it reports a problem, so back up its data.
- `age_s` is above zero only for an idle laptop GPU: it is asked rarely, so that it can fall asleep.

## What works on which hardware

| | Temperature | Load, clocks | Power |
|---|---|---|---|
| Intel CPU, about 2008 and newer | every core and the package | ✓ | ✓ (2011 and newer) |
| AMD Ryzen, Threadripper, EPYC | the CPU and every chiplet | ✓ | ✓ |
| Older AMD CPUs | – | ✓ | – |
| NVIDIA GPU | ✓ | ✓ | ✓ on desktops |
| AMD and Intel GPUs | if the driver reports it, as in Task Manager | ✓ | – |
| NVMe, SATA SSD and hard disks | ✓ | wear; activity only for agents | – |

- Tested on Windows 11 with an Intel CPU and an NVIDIA card. Not tested yet: Windows 10, AMD processors (the sensor addresses come from the Linux kernel driver), AMD and Intel GPUs, laptops with two GPUs. If you have one of these, please open an issue and say how it went.
- The discrete GPU of a laptop is not woken up: while it sleeps, the widget says so and shows no numbers.
- If you update the NVIDIA driver without restarting Windows, restart the widget: until then the power of the card is missing.
- Sleeping hard disks are left alone, and an idle one is not asked either, so its temperature may be missing.
- Disks behind drivers that are not part of Windows, such as Intel RST/VMD, show only their name; agents also get their activity (asking about temperature and wear can hang some of those drivers). The same goes for the eMMC memory of inexpensive laptops, which has not been tested yet. External disks are not shown.
- Motherboard fans and voltages are not read.

## Safety

- The widget only reads sensors. It changes nothing in the hardware and sends nothing over the network.
- It runs with administrator rights, so nobody else must be able to replace its files. `Program Files` is protected by Windows. Outside it the installer accepts only a new or empty folder directly on an NTFS drive, like `D:\HW Widget`, and sets the same permissions there. Do not choose an external drive: its files can be changed on another PC.
- Agents only read the numbers. Like any other program, they can open or close the widget.
- Uninstalling removes the program, its scheduled task and your settings, but not the PawnIO driver, because other programs may use it (it has its own entry in *Settings → Apps*). Remove the `hw-widget` server from your agents yourself, for example with `claude mcp remove hw-widget`.

## Build

You need a current stable [Rust](https://rustup.rs) with the usual MSVC toolchain (it asks for the Visual Studio Build Tools) and, for the installer, [Inno Setup 7](https://jrsoftware.org/isdl.php).

```powershell
cargo build --release
& "C:\Program Files\Inno Setup 7\ISCC.exe" installer\hw-widget.iss
```

The installer appears in `dist`. How it works inside is described in [docs/design.md](docs/design.md) (in Russian, like the comments in the code).

## License

[MIT](LICENSE). Licenses of the components: [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
