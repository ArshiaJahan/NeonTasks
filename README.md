<p align="center">
  <img src="art/logo_wordmark.png" alt="NEONTASKS" width="560" />
</p>

<p align="center"><b>A neon task manager that also tells you where every process came from:<br/>
who started it, where it's installed, who published and signed it, and which project it belongs to.</b><br/>
Part of <b>NeonTools</b>. Windows and macOS (Apple Silicon).</p>

<p align="center"><img src="art/splash.png" alt="" width="860" /></p>

---

## Quick start

1. **Download** from [Releases](../../releases/latest):
   - **Windows:** run `NEONTASKS_<version>_x64-setup.exe`.
   - **macOS:** open `NEONTASKS_<version>_aarch64.dmg` and drag NEONTASKS to Applications.
2. Live meters are along the top. Below them, every running process is grouped into **Apps**, **Background** and **System**.
3. **Click a process** to see where it came from, how busy it has been, and what you can do with it.
4. Closing the window hides it to the tray. Bring it back with <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>T</kbd> or the tray icon.
5. Some system processes and all service controls need administrator rights. Press **Run as admin** to restart NEONTASKS elevated.

<p align="center"><img src="docs/img/neontasks-guide.png" alt="Quick guide: meters, views, filters, origin column, process details" width="980" /></p>
<p align="center"><sub>Shown with demo data.</sub></p>

### Where a process came from
| What | How NEONTASKS works it out |
|---|---|
| **Launched** | From the parent chain. It shows **YOU** (started from Explorer / Finder), **STARTUP** (a sign-in entry), **SERVICE** (a Windows service, or a process a service started), **TASK** (Task Scheduler), **TERMINAL** (a shell), **CHILD** (another app started it), **CORE** (part of the OS) or **ORPHAN** (its parent has exited). |
| **Parent chain** | The full line of ancestors, for example `explorer.exe › WindowsTerminal.exe › pwsh.exe › node.exe`. Click any link to jump to that process. |
| **Installed in** | Windows / macOS, Program Files / Applications, a Store app, your user folder, ProgramData, the command line, a Temp folder, or somewhere else. |
| **Publisher** | Company, product and version from the file. |
| **Signature** | Whether the file has a valid digital signature. |
| **Workspace** | If the program or its working folder is inside a [NEONWORKSPACE](https://github.com/ArshiaJahan/NeonWorkspaceManager) workspace, the row gets a **WS** chip and the workspace name. |
| **Services** | For service host processes, which services run inside them. |

### Processes: views, filters, actions
- **Views:**
  - **Grouped:** one row per program, with its instances summed up. Expand the row to see each process.
  - **Tree:** parent and child processes.
  - **List:** every process as a flat list.
- **Filters:**
  - **Apps**
  - **Background**
  - **System**
  - **Workspaces:** processes inside a NEONWORKSPACE project.
  - **Unusual:** processes running from a Temp folder, or ones that start automatically from a user folder and have no publisher.
- **Search** (<kbd>Ctrl</kbd>+<kbd>F</kbd>) matches the name, PID, path, publisher, window title and workspace.
- **Actions** (in the detail panel or on right-click):
  - **End task** (<kbd>Del</kbd>) or **End process tree** (<kbd>Shift</kbd>+<kbd>Del</kbd>). NEONTASKS asks first, and warns you about system processes.
  - **Suspend / Resume**.
  - **Priority**, from Low to Realtime.
  - **Open file location**, **Search online**, **Copy details**.
  - **Alert when CPU > 80%** and **Alert when it exits**.

<p align="center"><img src="docs/img/neontasks-tabs.png" alt="Performance, startup, network and alerts tabs" width="980" /></p>

### The other tabs
| Tab | What it does |
|---|---|
| **Performance** | Five minutes of CPU (with a bar per thread), memory and page file, GPU (with the top GPU users), disk read/write and network up/down. Also shows what's using the most right now. |
| **Startup** | Everything that starts when you sign in: Run keys and Startup folders on Windows, LaunchAgents and LaunchDaemons on macOS. Shows the publisher and whether it's running now. On Windows you can enable or disable an entry the same way Task Manager does; nothing gets uninstalled. |
| **Services** | Every Windows service with its state, start type and PID. You can start, stop or restart a service (this needs **Run as admin**). On macOS this tab lists launchd jobs. |
| **Network** | Listening ports and open connections for each process. Double-click a row to jump to its process. |
| **Alerts** | Watch rules, for example: any process over 90% CPU for 30 s; total memory over 92%; Unity using more than 4 GB; python starts or exits. Alerts show inside the app and are silent. You can turn on system notifications in Settings. |

Shortcuts: <kbd>Ctrl</kbd>+<kbd>1</kbd>…<kbd>6</kbd> switch tabs, arrow keys move through the list, <kbd>Enter</kbd> opens details, <kbd>Esc</kbd> closes them.

## Works with the other Neon apps

The NeonTools apps can see each other's windows and arrange themselves so they never overlap. Nothing needs setting up.

- **NEONREMEMBER** and **NEONCAP** sit in the **bottom-right corner, right above the taskbar**, stacked on top of each other. Whichever you opened first sits at the bottom. Close one and the others slide down. If the screen is too short for both, the newer one gets a little shorter, or moves into a second column.
- **NEONCLIPBOARD** docks to its edge right beside that corner stack.
- **Big windows** (NEONTASKS, NEONWORKSPACE, NEONDISK) keep out of the space those panels use. The maximize button fills only the free area, and a window that had to shrink grows back when a panel closes. Drop one next to another Neon window and it snaps alongside.
- If you have Windows' **Text size** setting enlarged, the narrow panels zoom their contents to fit instead of cutting text off.

<p align="center"><img src="docs/img/neon-docking.png" alt="Neon apps docked together: corner stack, clipboard beside it, big window making room" width="980" /></p>

## Data and privacy

Everything stays on your machine. NEONTASKS only reads process information locally. Settings and alert rules are stored in `settings.json` in your app-data folder (`%APPDATA%\NeonTasks` on Windows, `~/Library/Application Support/NeonTasks` on macOS). The only thing that contacts the internet is **Search online**, which opens your browser with the process name.

## Build from source

```powershell
npm install
npm run tauri dev     # run
npm run tauri build   # installer in src-tauri/target/release/bundle
```

Requires Rust (stable) and Node 18+. Built with Tauri 2.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
