# StreamZip (`strzip`)

StreamZip is a Windows-first archive downloader and extractor built for unpacking large multi-part releases (such as 100 GB+ games or media packs) when you do not have twice the drive space sitting free.

Normally, unpacking a 100 GB archive leaves you temporarily holding both the 100 GB archive and the 100 GB extracted folder at the same time—requiring at least 200 GB of free space. StreamZip removes finished archive parts (or reclaims space inside standalone `.zip` files on Windows NTFS drives) as it unpacks, so you only need roughly enough room for the final unpacked files plus one active chunk.

## Screenshots

<!-- Upload the 8 captured screenshots from the screenshots folder and paste the GitHub image links below:
- 01-gui-home-unpacker.png        : Desktop app landing screen with "How It Works" banner
- 02-gui-links-preferences.png   : Links/pattern tab with Preferences drawer expanded
- 03-gui-clipboard-links.png     : Automatic Clipboard Link detection and sorting
- 08-gui-completed.png           : Completion view with space-freed telemetry and activity log
- 04-gui-guide-faq.png           : Built-in plain-English Guide & FAQ page
- 05-gui-cli-reference.png       : Built-in copyable CLI examples and flag reference
- 06-tui-interactive.png         : Interactive Terminal UI launcher (--tui)
- 07-tui-dashboard.png           : Live Terminal progress dashboard
-->

_Screenshots will be added right here once uploaded._

---

## What Changed in This Update

StreamZip started as a terminal-only extractor. This update turns it into a full desktop app and automated multi-part downloader (~16,000 lines of new and updated Rust code across the engine, downloader, GUI, TUI, and safety layers):

1. **Desktop App by Default (`--gui`)**: Double-clicking `strzip.exe` opens a custom-framed light desktop window with drag-and-drop support, smooth scrolling, spring-animated controls, live transfer sparklines, and a built-in plain-English **Guide, FAQ & Command Reference**.
2. **Automated Multi-Part Downloader + Extract Pipeline**: Feed StreamZip a `.txt` list of direct links, links copied to your clipboard, or a numbered range pattern like `Pack.part{01..76}.rar`. It streams parts straight to disk in parallel, handles internet drops unattended, automatically stitches into extraction once downloads finish, and cleans up the downloaded archive parts afterward.
3. **Resilient Background Downloading**: Downloads write to `<filename>.downloading` (zero full-file RAM buffering). If Wi-Fi drops, a connection resets, or a server throttles requests, StreamZip waits patiently with exponential backoff (`Retry-After` aware) and resumes from the exact byte via HTTP `Range` (`206 Partial Content`). Windows idle sleep is paused automatically while a job runs.
4. **Full `.7z` & Split `.7z.001` Support**: Added a virtual concatenated multi-volume reader for `.7z` and `.7z.001` / `.7z.002` archives with pre-flight verification and automatic cleanup upon completion.
5. **Safer Multi-Part RAR & NTFS ZIP Cleanup**: Multi-part `.rar` (`.part01.rar`, `.r00`) extraction deletes each finished earlier volume immediately mid-stream—even when a single large file spans dozens of parts—as soon as `unrar` moves to the next volume. Standalone `.zip` files use Windows NTFS sparse hole-punching (`FSCTL_SET_ZERO_DATA`) to free compressed sectors immediately as each inner file is written and verified, without double-counting reclaimed space.
6. **Interactive Terminal Launcher (`--tui`) & Shared Config**: Added a keyboard-driven terminal menu alongside the live `ratatui` progress dashboard, plus a button in both interfaces to switch seamlessly between Desktop Window and Terminal View. Preferences save automatically to your user `config.json` and apply across GUI, TUI, and CLI.
7. **Windows Explorer Right-Click Integration**: Added `install_context_menu.bat` and `uninstall_context_menu.bat` (per-user registry, no administrator prompt needed) so you can right-click archives or `.txt` URL lists straight from Windows Explorer.

---

## How Space-Saving Works

StreamZip adapts how it reclaims disk space based on the archive format:

| Format | Examples | How Space Is Saved |
|---|---|---|
| Multi-part RAR | `Game.part01.rar`, `Game.r00` | Deletes each earlier volume mid-stream as soon as extraction moves cleanly into later parts. |
| Split 7-Zip | `Pack.7z.001`, `Pack.7z.002` | Extracts seamlessly across `.7z.00N` parts and cleans up the source volumes once unpacking finishes. |
| Single ZIP (Windows NTFS) | `Backup.zip` | Releases each file's compressed sectors on disk right after CRC check (`FSCTL_SET_ZERO_DATA`), then removes the empty shell at the end. |
| Single solid RAR / 7z / Tarball | `Mod.rar`, `Archive.7z`, `Bundle.tar.gz` | Solid streams cannot safely discard front bytes mid-read; extracts normally, then deletes the source archive at the end. |

Note: Real-time `.zip` sector freeing requires an NTFS-formatted Windows drive. On exFAT or FAT32 drives (such as some USB flash drives), StreamZip still unpacks safely and deletes the `.zip` once extraction completes.

---

## Using StreamZip (Everyday Guide)

### Desktop App

Run `strzip.exe` to open the desktop window. You have three tabs under **Set up your unpack**:

- **From Computer**: Drag and drop any `.rar`, `.zip`, `.7z`, `.tar.gz`, `.tgz`, or `.txt` URL file onto the window—or use **Choose Archive...** / **Choose Link List (.txt)**. For multi-part archives, pick Part 1 (`.part01.rar`, `.r00`, or `.7z.001`); StreamZip discovers and sorts the rest automatically.
- **Clipboard Links**: Copy a batch of direct `http://` or `https://` download links in your browser, then switch to **Clipboard Links**. StreamZip pulls out valid URLs, strips duplicates, sorts part numbers in natural order, and shows a preview list before downloading.
- **Links or Pattern**: Paste URLs directly (blank lines and `#` comments are ignored), attach a `.txt` file, or enter one brace range such as:
  ```text
  https://example.com/GamePack.part{01..24}.rar
  ```
  Leading zeros (`01`..`24` vs `1`..`24`) are preserved automatically.

**Options on the main screen:**
- **Where should files go?** Leave blank (`Automatic`) to extract cleanly into a subfolder next to your archive or download, or click **Browse...** to choose any drive/folder.
- **Password (if locked)**: Optional password for encrypted `.rar`, `.zip`, or `.7z` archives.
- **Check files for errors before unpacking**: Verifies archive integrity upfront before deleting any parts.
- **Keep the original archive files afterward**: Disables auto-cleanup so downloaded parts and archives stay on disk alongside extracted files.
- **Save progress checkpoint file**: Keeps the `.streamzip_journal_*.json` resume note after completion. Mid-run crash/pause recovery is always active even when this is left off.

### Preferences, Terminal View & Guide

From the top bar of the desktop window:
- **How It Works**: Toggles a quick 3-step banner with a direct button to open the full **Guide, Features & Command Reference** page.
- **Preferences**:
  - **Default view when opening**: Choose whether double-clicking `strzip.exe` opens **Desktop Window** or **Terminal UI**.
  - **Simultaneous downloads (1–16)**: Sets how many archive parts download in parallel (default `4`; CLI supports `1–64`).
  - **Skip per-file log for max speed**: Hides individual file log lines during extraction to maximize throughput on archives containing tens of thousands of small files.
  - **Default destination**: Save or clear a permanent default extraction folder.
- **Terminal View**: Closes the GUI cleanly and launches the interactive Terminal UI in a console window (and pressing `G` in Terminal UI hops back to the Desktop Window and closes the console tab).

### If Your Internet Drops or You Need to Stop

- Downloaded parts stream to `<filename>.downloading` inside `<output>/.strzip_downloads` (or your custom `--download-dir`).
- If the network drops out completely, workers pause cleanly (`Waiting for net...`) and resume automatically when connectivity returns using HTTP `Range` requests—picking up at the exact byte already saved on disk.
- Clicking **Stop Safely** (or pressing `Q` / `Ctrl+C` in terminal mode) finishes active disk flushes and saves both `.downloading` partial files and the `.streamzip_journal_*.json` extraction checkpoint so running the same job again picks up where you left off.

---

## Installation

### Option 1: Windows Pre-Built Release

1. Download the release ZIP from [GitHub Releases](https://github.com/v-lenn/StreamZip/releases) and extract it to a permanent folder (for example, `C:\Tools\StreamZip\`).
2. Double-click `strzip.exe` to launch the desktop window.
3. Optional conveniences included in the folder:
   - **`install_context_menu.bat`**: Adds right-click **Extract with StreamZip** (`.rar`, `.zip`, `.7z`, `.gz`, `.tgz`, `.001`) and **Download & Extract with StreamZip** (`.txt` URL lists) to Windows Explorer for your user account (no admin rights needed; on Windows 11, check *Show more options* or `Shift + Right-Click`). Run **`uninstall_context_menu.bat`** anytime to remove those entries.
   - **`install_to_path.bat`**: Adds the folder to your Windows User `PATH` so you can run `strzip` from any PowerShell or Command Prompt window.

### Option 2: Build from Source

Requires the [Rust toolchain](https://rustup.rs/) (on Windows, with the MSVC build tools installed):

```powershell
git clone https://github.com/v-lenn/StreamZip.git
cd StreamZip
cargo build --release
```

The optimized binary will be written to `target\release\strzip.exe` (or run `cargo install --path .` to install `strzip` directly into Cargo's bin directory).

---

## Command-Line Usage (`strzip`)

All preferences saved in the desktop app or interactive TUI also apply as defaults when using the command line, unless overridden by a flag.

```powershell
# Unpack a multi-part archive (finds all parts automatically, deletes finished volumes)
strzip "D:\Downloads\Game.part01.rar"

# Unpack a split 7z set into a specific drive folder with upfront integrity check
strzip "D:\Downloads\Pack.7z.001" -o "E:\Games" --verify-first

# Download from a .txt file of links using 6 parallel streams, then extract and clean up
strzip --urls links.txt -o "D:\Games" --concurrency 6

# Expand a numbered URL range automatically (preserves zero-padding)
strzip --url-pattern "https://example.com/Pack.part{01..24}.rar"

# Pull links straight from clipboard and disable per-file logging for peak SSD speed
strzip --clipboard --verify-first --no-log

# Keep downloaded parts and original archives instead of deleting them
strzip "D:\Downloads\Archive.zip" --keep

# Open the Interactive Terminal UI or force the Desktop GUI with a preloaded file
strzip --tui
strzip "D:\Downloads\Game.part01.rar" --gui
```

### All CLI Options

| Flag | Short | Description |
|---|---|---|
| `[ARCHIVE]` | | Local archive, first volume (`.part01.rar`, `.r00`, `.7z.001`), or dragged `.txt` URL list |
| `--urls <FILE>` | | Download URLs listed one per line (ignores blank lines and `#` comments) |
| `--url-pattern <PATTERN>` | | Expand numbered brace pattern (e.g. `https://example.com/File.part{01..76}.rar`) |
| `--clipboard` | | Read `http://` / `https://` download links directly from the system clipboard |
| `--download-dir <DIR>` | | Staging directory for downloaded parts (default: `<output>/.strzip_downloads`) |
| `--concurrency <N>` | | Parallel download streams (`1–64`, default `4` or configured preference) |
| `--output <DIR>` | `-o` | Destination folder for extracted files |
| `--password <PASSWORD>` | `-p` | Password for encrypted archives |
| `--verify-first` | | Verify archive integrity before starting extraction or deleting anything |
| `--keep` | `-k` | Keep original archive files and downloaded parts afterward |
| `--clean` | | Ignore previous resume journal and extract fresh from the beginning |
| `--keep-journal` | | Keep `.streamzip_journal_*.json` file after successful extraction |
| `--no-log` | | Disable per-file log output to maximize speed on archives with many small files |
| `--no-tui` | | Disable full-screen terminal UI and print plain text progress lines |
| `--gui` | | Launch the Desktop Window (optionally preloaded with an archive/URL source) |
| `--tui` | | Launch the Interactive Terminal UI menu |
| `--chunk-size <MB>` | `-c` | Legacy truncation step flag in MB (`default: 512`) |
| `--config-path` | | Print the saved `config.json` path (creating defaults if absent) and exit |
| `--help` | `-h` | Print CLI help |
| `--version` | `-V` | Print version |

---

## Safety & Troubleshooting

- **Path Traversal & Windows Filename Checks**: Archive entries are sanitized before any directory or file is created—blocking `..` parent traversal, rooted/UNC paths, control characters, and reserved Windows device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`).
- **Pre-Flight Space Warnings**: Before downloading (via `HEAD` / `Range` probe `Content-Length` headers) and before extracting, StreamZip checks available free disk space and surfaces an early warning if space looks tight.
- **Unpacking Crashed Mid-Way**: Re-run the exact same command or click start again on the same file/links without `--clean`; completed files and deleted volumes recorded in the journal are skipped automatically, and incomplete `.downloading` files resume cleanly.
- **Why did `.part01.rar` disappear while unpacking?** That is delete-as-you-go working as intended once extraction reads past Volume 1. Turn on **Keep the original archive files afterward** (or pass `-k` / `--keep`) if you want to retain the source volumes.
