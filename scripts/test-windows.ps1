# Drives a test build of the Windows app from outside and checks what it did. It uses a
# folder of its own (BLANKR_TEST_DIR) and never installs a keyboard hook, but it does
# use the real clipboard and switch Windows between light and dark (putting your choice
# back at the end), so run it on a build machine or a spare PC.
#
#   cargo build --features blankr-editor/test-hooks,blankr-panel/test-hooks
#   pwsh scripts/test-windows.ps1 -Binaries target\debug -Output test-results
param(
    [Parameter(Mandatory)] [string] $Binaries,
    [Parameter(Mandatory)] [string] $Output
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class Native {
    [StructLayout(LayoutKind.Sequential)]
    struct CopyData { public IntPtr Mark; public int Length; public IntPtr Data; }
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    delegate bool Visit(IntPtr window, IntPtr extra);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32.dll")]
    static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, ref CopyData data,
        uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Visit visit, IntPtr extra);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetClassName(IntPtr window, StringBuilder name, int length);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, string text,
        uint flags, uint timeout, out IntPtr result);

    // What Windows tells every window when light or dark is chosen.
    public static void AnnounceColors() {
        IntPtr result;
        SendMessageTimeout((IntPtr)0xFFFF, 0x001A, IntPtr.Zero, "ImmersiveColorSet", 2, 2000, out result);
    }

    // A message to the program whose hidden window has this title.
    public static bool Send(string title, string text) {
        IntPtr window = FindWindowEx(IntPtr.Zero, IntPtr.Zero, "Blankr.Messages", title);
        if (window == IntPtr.Zero) return false;
        byte[] bytes = Encoding.UTF8.GetBytes(text);
        IntPtr memory = Marshal.AllocHGlobal(bytes.Length);
        Marshal.Copy(bytes, 0, memory, bytes.Length);
        CopyData data = new CopyData { Mark = (IntPtr)0x426C6E6B, Length = bytes.Length, Data = memory };
        IntPtr result;
        SendMessageTimeout(window, 0x004A, IntPtr.Zero, ref data, 2, 5000, out result);
        Marshal.FreeHGlobal(memory);
        return result == (IntPtr)1;
    }

    // The first visible descendant of a window with this class.
    public static IntPtr Child(IntPtr parent, string cls) {
        IntPtr found = IntPtr.Zero;
        EnumChildWindows(parent, (window, extra) => {
            StringBuilder name = new StringBuilder(256);
            GetClassName(window, name, name.Capacity);
            if (name.ToString() == cls && IsWindowVisible(window)) { found = window; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
"@

$Output = (New-Item -ItemType Directory -Force $Output).FullName
$work = Join-Path $Output "work"
Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
$data = (New-Item -ItemType Directory -Force (Join-Path $work "data")).FullName
$programs = (New-Item -ItemType Directory -Force (Join-Path $work "programs")).FullName
New-Item -ItemType Directory -Force (Join-Path $work "Desktop") | Out-Null
Copy-Item (Join-Path $Binaries "blankr.exe") (Join-Path $programs "Blankr.exe")
Copy-Item (Join-Path $Binaries "blankr-panel.exe") (Join-Path $programs "BlankrPanel.exe")
$env:BLANKR_TEST_DIR = $work

$failures = [System.Collections.Generic.List[string]]::new()
function Check($condition, [string] $what) {
    if ($condition) { Write-Host "  ok    $what" } else { Write-Host "  FAIL  $what"; $failures.Add($what) }
}

function Wait-For([scriptblock] $condition, [int] $seconds = 15) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 200
    }
    return $false
}

function Window([string] $class) {
    [Native]::FindWindowEx([IntPtr]::Zero, [IntPtr]::Zero, $class, [NullString]::Value)
}

function Panel-Send([string] $name, [string] $value = "") {
    if (-not [Native]::Send("com.blankr.app.test.panel", "$name`0$value")) {
        Check $false "the helper accepted the message $name"
    }
    Start-Sleep -Milliseconds 700
}

function Screenshot([string] $name) {
    $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = [System.Drawing.Bitmap]::new($bounds.Width, $bounds.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $picture.Save((Join-Path $Output "$name.png"))
    $graphics.Dispose(); $picture.Dispose()
}

# One window, even where others cover it.
function Window-Shot([IntPtr] $window, [string] $name) {
    $rect = [Native+Rect]::new()
    [Native]::GetWindowRect($window, [ref] $rect) | Out-Null
    $width = $rect.Right - $rect.Left; $height = $rect.Bottom - $rect.Top
    if ($width -le 0 -or $height -le 0) { return }
    $picture = [System.Drawing.Bitmap]::new($width, $height)
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $dc = $graphics.GetHdc()
    [Native]::PrintWindow($window, $dc, 2) | Out-Null
    $graphics.ReleaseHdc($dc)
    $picture.Save((Join-Path $Output "$name.png"))
    $graphics.Dispose(); $picture.Dispose()
}

# The color of one point of a window, as "R,G,B".
function Pixel([IntPtr] $window, [int] $x, [int] $y) {
    $rect = [Native+Rect]::new()
    [Native]::GetWindowRect($window, [ref] $rect) | Out-Null
    $width = $rect.Right - $rect.Left; $height = $rect.Bottom - $rect.Top
    if ($x -lt 0) { $x += $width }
    if ($y -lt 0) { $y += $height }
    $picture = [System.Drawing.Bitmap]::new($width, $height)
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $dc = $graphics.GetHdc()
    [Native]::PrintWindow($window, $dc, 2) | Out-Null
    $graphics.ReleaseHdc($dc)
    $color = $picture.GetPixel($x, $y)
    $graphics.Dispose(); $picture.Dispose()
    "$($color.R),$($color.G),$($color.B)"
}

# How many sampled points inside a window's writing area differ from the area's first
# one, as seen on screen (a web view does not draw into PrintWindow): 0 means blank.
function Drawn([IntPtr] $window) {
    $rect = [Native+Rect]::new()
    [Native]::GetWindowRect($window, [ref] $rect) | Out-Null
    $width = $rect.Right - $rect.Left - 100; $height = $rect.Bottom - $rect.Top - 160
    $picture = [System.Drawing.Bitmap]::new($width, $height)
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $graphics.CopyFromScreen($rect.Left + 20, $rect.Top + 100, 0, 0, $picture.Size)
    $first = $picture.GetPixel(0, 0).ToArgb()
    $count = 0
    for ($y = 0; $y -lt $height; $y += 3) {
        for ($x = 0; $x -lt $width; $x += 3) {
            if ($picture.GetPixel($x, $y).ToArgb() -ne $first) { $count++ }
        }
    }
    $graphics.Dispose(); $picture.Dispose()
    $count
}

# The color on screen at one point inside a window, as "R,G,B".
function Screen-Pixel([IntPtr] $window, [int] $x, [int] $y) {
    $rect = [Native+Rect]::new()
    [Native]::GetWindowRect($window, [ref] $rect) | Out-Null
    if ($x -lt 0) { $x += $rect.Right - $rect.Left }
    if ($y -lt 0) { $y += $rect.Bottom - $rect.Top }
    $picture = [System.Drawing.Bitmap]::new(1, 1)
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $graphics.CopyFromScreen($rect.Left + $x, $rect.Top + $y, 0, 0, $picture.Size)
    $color = $picture.GetPixel(0, 0)
    $graphics.Dispose(); $picture.Dispose()
    "$($color.R),$($color.G),$($color.B)"
}

$personalize = "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize"
function Personal([string] $name) {
    (Get-ItemProperty $personalize -Name $name -ErrorAction SilentlyContinue).$name
}
function Set-Personal([string] $name, $value) {
    if ($null -eq $value) {
        Remove-ItemProperty $personalize -Name $name -ErrorAction SilentlyContinue
    } else {
        New-ItemProperty $personalize -Name $name -Value $value -PropertyType DWord -Force | Out-Null
    }
    [Native]::AnnounceColors()
    Start-Sleep -Milliseconds 900
}

function Query([string] $database, [string] $sql) {
    $script = "import sqlite3, sys; c = sqlite3.connect(sys.argv[1]); " +
        "print('\n'.join('|'.join(str(v) for v in row) for row in c.execute(sys.argv[2])))"
    $path = Join-Path $data "Panel\$database"
    if (-not (Test-Path $path)) { return "" }
    (python -I -c $script $path $sql) -join "`n"
}

function Start-Program([string] $name, [string[]] $arguments, [string] $log) {
    $options = @{
        FilePath = Join-Path $programs $name
        PassThru = $true
        RedirectStandardError = Join-Path $Output "$log.err.txt"
        RedirectStandardOutput = Join-Path $Output "$log.out.txt"
    }
    if ($arguments) { $options.ArgumentList = $arguments }
    $process = Start-Process @options
    $process.Handle | Out-Null   # Keeps the exit code readable after it ends.
    $process
}

function Memory($process) {
    $process.Refresh()
    "{0:N1} MB working set, {1:N1} MB private" -f ($process.WorkingSet64 / 1MB), ($process.PrivateMemorySize64 / 1MB)
}

$measurements = [System.Collections.Generic.List[string]]::new()
$panel = $null; $editor = $null
New-Item $personalize -ErrorAction SilentlyContinue | Out-Null
$themeBefore = Personal "AppsUseLightTheme"
$effectsBefore = Personal "EnableTransparency"
function Settings { Get-Content (Join-Path $data "settings.json") -Raw | ConvertFrom-Json }
try {
    Set-Personal "AppsUseLightTheme" 0
    Set-Personal "EnableTransparency" 1
    '{ "runInBackground": true, "glassTransparency": 0 }' | Set-Content (Join-Path $data "settings.json")

    Write-Host "Tray helper"
    $panel = Start-Program "BlankrPanel.exe" @("--show", "notes") "panel"
    Check (Wait-For { (Window "Blankr.Panel") -ne [IntPtr]::Zero }) "the panel opens"
    $window = Window "Blankr.Panel"
    Start-Sleep -Seconds 1
    Check ([Native]::IsWindowVisible($window)) "the panel is visible"
    Window-Shot $window "panel-notes-empty"

    Write-Host "Quick Notes"
    Panel-Send "testKey" "78,1"   # Ctrl+N
    $text = [Native]::Child($window, "RICHEDIT50W")
    Check ($text -ne [IntPtr]::Zero) "a new note has a text area"
    foreach ($character in "Smoke test note".ToCharArray()) {
        [Native]::PostMessage($text, 0x0102, [IntPtr][int]$character, [IntPtr]1) | Out-Null
    }
    Start-Sleep -Seconds 2
    Check ((Query "notes.db" "select body from notes where deleted_at is null") -eq "Smoke test note") "typing is saved"
    Window-Shot $window "panel-notes"

    Write-Host "Clipboard History"
    Panel-Send "showPanel" "clipboard"
    Window-Shot $window "panel-clipboard-off"
    Set-Clipboard "copied before recording was on"
    Start-Sleep -Seconds 1
    Check ((Query "clipboard.db" "select count(*) from items") -eq "0") "nothing is recorded until it is turned on"
    Panel-Send "testTool" "record"
    Set-Clipboard "hello from the smoke test"
    Check (Wait-For { (Query "clipboard.db" "select count(*) from items") -eq "1" }) "copied text is recorded"

    $private = [System.Windows.Forms.DataObject]::new()
    $private.SetData([System.Windows.Forms.DataFormats]::UnicodeText, "marked private by its app")
    $private.SetData("ExcludeClipboardContentFromMonitorProcessing",
        [System.IO.MemoryStream]::new([byte[]](1, 0, 0, 0)))
    [System.Windows.Forms.Clipboard]::SetDataObject($private, $true)
    Start-Sleep -Seconds 1
    Set-Clipboard "ghp_abcdefghijklmnopqrstuvwxyz0123456789"
    Start-Sleep -Seconds 1
    Check ((Query "clipboard.db" "select count(*) from items") -eq "1") "private copies and access tokens are skipped"

    $image = [System.Drawing.Bitmap]::new(120, 80)
    $graphics = [System.Drawing.Graphics]::FromImage($image)
    $graphics.Clear([System.Drawing.Color]::SteelBlue); $graphics.Dispose()
    [System.Windows.Forms.Clipboard]::SetImage($image)
    Check (Wait-For { (Query "clipboard.db" "select count(*) from items where title like 'Image 120%'") -eq "1" }) `
        "a copied image is recorded"

    $files = [System.Collections.Specialized.StringCollection]::new()
    $files.Add((Join-Path $programs "Blankr.exe")) | Out-Null
    [System.Windows.Forms.Clipboard]::SetFileDropList($files)
    Check (Wait-For { (Query "clipboard.db" "select count(*) from items where text like '%Blankr.exe'") -eq "1" }) `
        "copied files are recorded"
    Start-Sleep -Seconds 1
    Window-Shot $window "panel-clipboard"

    # Reopened, so the newest entry is the one selected.
    Panel-Send "testKey" "27,0"
    Panel-Send "showPanel" "clipboard"
    Panel-Send "testKey" "40,0"   # Down: from the newest to the one before it, the image.
    Panel-Send "testKey" "13,0"   # Return
    Check ([System.Windows.Forms.Clipboard]::ContainsImage()) "choosing an entry puts it back on the clipboard"
    Check ((Query "clipboard.db" "select count(*) from items") -eq "3") "putting it back adds no new entry"

    Write-Host "Keep Awake and Cleaning Mode"
    Panel-Send "showPanel" "other"
    Panel-Send "testTool" "awake"
    $requests = (powercfg /requests) -join "`n"
    Check ($requests -match "Blankr\. Keep Awake") "Keep Awake is registered with Windows"
    Window-Shot $window "panel-other-awake"
    Panel-Send "testTool" "awake"
    Check (-not (((powercfg /requests) -join "`n") -match "Blankr\. Keep Awake")) "switching it off releases it"
    Panel-Send "testTool" "cleaning"
    Check ((Window "Blankr.Cleaning") -ne [IntPtr]::Zero) "Cleaning Mode covers the screen"
    Screenshot "cleaning"
    Panel-Send "testExitKeys" "1"
    Start-Sleep -Seconds 4
    Check ((Window "Blankr.Cleaning") -eq [IntPtr]::Zero) "holding both Shift keys ends it"

    Write-Host "Settings and appearance"
    Panel-Send "showPanel" "settings"
    Check ((Pixel $window 12 12) -eq "0,0,0") "dark and solid is pure black"
    Window-Shot $window "panel-settings-dark"
    Panel-Send "testGlass" "60"
    Check ((Settings).glassTransparency -eq 60) "the glass setting is saved"
    Screenshot "panel-dark-glass"
    Set-Personal "AppsUseLightTheme" 1
    Screenshot "panel-light-glass"
    Panel-Send "testGlass" "0"
    Check ((Pixel $window 12 12) -eq "255,255,255") "switching Windows to light turns the open panel pure white"
    Window-Shot $window "panel-settings-light"
    foreach ($tab in "notes", "clipboard", "other") {
        Panel-Send "showPanel" $tab
        Window-Shot $window "panel-$tab-light"
    }
    Set-Personal "AppsUseLightTheme" 0
    Check ((Pixel $window 12 12) -eq "0,0,0") "and back to pure black"
    Panel-Send "testGlass" "60"
    Panel-Send "testKey" "27,0"   # Escape closes the panel.
    Check (-not [Native]::IsWindowVisible($window)) "Escape closes the panel"
    Start-Sleep -Seconds 5
    $measurements.Add("Tray helper, panel closed: $(Memory $panel)")
    $before = $panel.TotalProcessorTime
    Start-Sleep -Seconds 10
    $panel.Refresh()
    $used = ($panel.TotalProcessorTime - $before).TotalMilliseconds
    $measurements.Add("Tray helper, processor time over 10 idle seconds: $used ms")
    Panel-Send "quitPanel" "update"
    Check ($panel.WaitForExit(10000)) "the helper quits when asked"
    Check ($panel.ExitCode -eq 0) "the helper exits cleanly"

    Write-Host "Editor"
    $markdown = Join-Path $work "readme.md"
    "# Smoke test`n`nSome **bold** text, a [link](other.py) and code:`n`n``````python`nprint('hi')`n``````" |
        Set-Content $markdown
    $python = Join-Path $work "other.py"
    "def greet(name):`n    # a comment`n    return f'hello {name}'" | Set-Content $python
    $plain = Join-Path $work "plain.txt"
    "Plain note.`n- [ ] something to do" | Set-Content $plain
    $editor = Start-Program "Blankr.exe" @("`"$python`"", "`"$markdown`"") "editor"
    Check (Wait-For { $editor.Refresh(); $editor.MainWindowHandle -ne [IntPtr]::Zero }) "the editor opens"
    $editor.Refresh()
    $main = $editor.MainWindowHandle
    $waited = [System.Diagnostics.Stopwatch]::StartNew()
    $rendered = Wait-For { (Drawn $main) -gt 50 } 40
    Check $rendered "the Markdown preview is drawn over glass"
    $measurements.Add("Markdown preview drawn after $([int]$waited.Elapsed.TotalMilliseconds) ms")
    Screenshot "editor-markdown"
    Check ((Screen-Pixel $main 30 -60) -eq "0,0,0") "the dark preview is on pure black"
    if (-not $rendered) {
        # Tells a slow or broken web view apart from one that glass hides.
        $settings = Settings
        $settings.glassTransparency = 0
        $settings | ConvertTo-Json | Set-Content (Join-Path $data "settings.json")
        [Native]::Send("com.blankr.app.test.editor", "appearanceChanged`00") | Out-Null
        Start-Sleep -Seconds 3
        Write-Host "  note  solid window: $(Drawn $main) points drawn"
        Write-Host "  note  web view processes: $(@(Get-Process msedgewebview2 -ErrorAction SilentlyContinue).Count)"
        Screenshot "editor-markdown-solid"
        $settings.glassTransparency = 60
        $settings | ConvertTo-Json | Set-Content (Join-Path $data "settings.json")
        [Native]::Send("com.blankr.app.test.editor", "appearanceChanged`00") | Out-Null
    }
    $second = Start-Program "Blankr.exe" @("`"$plain`"") "editor-second"
    Check ($second.WaitForExit(10000)) "a second copy hands its file over and leaves"
    Start-Sleep -Seconds 2
    Screenshot "editor-note-dark-glass"
    $measurements.Add("Editor with three tabs: $(Memory $editor)")
    Set-Personal "AppsUseLightTheme" 1
    Screenshot "editor-note-light-glass"
    # The panel has quit, so the test writes the setting the slider would.
    $settings = Settings
    $settings.glassTransparency = 0
    $settings | ConvertTo-Json | Set-Content (Join-Path $data "settings.json")
    [Native]::Send("com.blankr.app.test.editor", "appearanceChanged`00") | Out-Null
    Start-Sleep -Seconds 1
    Screenshot "editor-note-light"
    Check ((Pixel $main -12 200) -eq "255,255,255") "the light toolbar is pure white when solid"
    Check ((Pixel $main 30 -60) -eq "255,255,255") "the light writing area is pure white"
    Set-Personal "AppsUseLightTheme" 0
    Screenshot "editor-note-dark"
    Check ((Pixel $main -12 200) -eq "0,0,0") "the open editor follows Windows back to pure black"
    Check ((Pixel $main 30 -60) -eq "0,0,0") "the dark writing area is pure black"
    $quit = Start-Program "Blankr.exe" @("--quit") "editor-quit"
    Check ($quit.WaitForExit(15000)) "--quit returns"
    Check ($editor.WaitForExit(10000)) "the editor closes when asked"
    Check ($editor.ExitCode -eq 0) "the editor exits cleanly"
    Check (Test-Path (Join-Path $data "session.json")) "the session is saved"
}
finally {
    Set-Personal "AppsUseLightTheme" $themeBefore
    Set-Personal "EnableTransparency" $effectsBefore
    foreach ($process in $panel, $editor) {
        if ($process -and -not $process.HasExited) { $process.Kill() }
    }
    $panics = Get-ChildItem $Output -Filter *.err.txt | Select-String -Pattern "panicked"
    Check (-not $panics) "nothing crashed"
    Get-ChildItem $Output -Filter *.err.txt | Where-Object Length | ForEach-Object {
        Write-Host "--- $($_.Name)"; Get-Content $_.FullName
    }
    $measurements | Set-Content (Join-Path $Output "measurements.txt")
    $measurements | ForEach-Object { Write-Host $_ }
}

if ($failures.Count) {
    Write-Host "$($failures.Count) check(s) failed."
    exit 1
}
Write-Host "All checks passed."
