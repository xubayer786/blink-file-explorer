# Blink File Explorer

A fast, Windows 11 style file explorer written in Rust (egui + Win32 shell APIs).

## Download

1. Open the [latest release](https://github.com/xubayer786/blink-file-explorer/releases/latest)
   and download **Blink.exe**.
2. Put it in a folder of its own (for example `Documents\Blink`) and double-click it.
3. Windows may show "Windows protected your PC" because the app isn't code-signed yet:
   click **More info → Run anyway**.

Blink is a single, self-contained executable (only system DLLs). Start it with an optional
folder: `Blink.exe D:\Photos`.

## Updates

Blink checks GitHub for a new version each time it starts. When one is out, an
**Update to x.y.z** button appears at the top right: click it, then **Restart now**.
You can also check by hand in Settings › About, or turn automatic checks off there.

### Publishing an update (maintainer)

```powershell
.\release.ps1 1.0.1 "What changed in this version"
```

This bumps the version, builds `dist\Blink.exe`, pushes the code and creates a GitHub release
with the exe attached. Everyone's Blink offers the update on its next start.

## Highlights

- **DirectLook** - select a file and hold **Space** to peek (closes on release) or tap Space
  to keep it open. Images (zoom/pan), video and audio, PDFs, code with syntax colours,
  CSV/XLSX tables, DOCX text and archive listings.
- **Compare** - select two images and press Space: side by side, slider or pixel
  difference (Tab cycles; zoom and pan stay in sync).
- **Convert** - right-click > Convert to, the Convert button, or **middle-click a file** for
  the format ring. JPEG, PNG, WebP, BMP, GIF, TIFF, ICO, PDF, DOCX, XLSX, CSV, TXT, ZIP and more.
  Audio/video formats need FFmpeg on PATH (`winget install ffmpeg`); Word/Excel/PowerPoint
  documents need Microsoft Office or LibreOffice.
- **Tabs** - Ctrl+T, Ctrl+W, Ctrl+Tab; Ctrl+click or middle-click a folder (in the list,
  sidebar or address bar) to open it in a new tab.
- **Renaming** - F2 (selects the name without the extension), Tab moves to the next item,
  slow second click renames, and F2 with several items selected opens batch rename
  (find/replace, numbering, case) with a live preview.
- Everyday basics: cut/copy/paste with the native Windows progress and conflict dialogs,
  Recycle Bin delete, undo (Ctrl+Z), drag and drop (also to and from other apps), the full
  Windows context menu (Show more options), properties, search (Enter searches subfolders),
  pins, hidden files, extensions, views (Ctrl+Shift+1..5 or Ctrl+wheel), preview pane (Alt+P).

## Settings

Ctrl+, (or ⋯ > Settings) opens Settings in its own tab: General, Appearance, Files and folders,
Context menu, DirectLook, Convert, Default app, Keyboard shortcuts and About. Every row changes
in one click, and the search box finds any setting. `Blink.exe --settings=3` opens straight to a
category (0 = General … 8 = About).

The right-click menu follows the Windows 11 layout. In Settings > Context menu you can show or hide
each item, reorder it, start from a preset, or switch to the classic menu. Shift+right-click
always shows the classic menu.

## Default file explorer

Options (the ... menu) > Make Blink the default, or from a terminal:

    Blink.exe --set-default     # folders, drives and Win+E open in Blink (current user only)
    Blink.exe --unset-default   # back to Windows File Explorer

No admin rights needed; everything is under HKCU and fully reversible. Special shell
locations (Control Panel, Recycle Bin, `shell:` paths) are still handed to Windows Explorer.

## Build

Needs the Rust GNU toolchain plus MinGW-w64 (`as`, `dlltool`). `build.ps1` looks for MinGW in
`%USERPROFILE%\.flint-mingw\mingw64\bin` and builds in `%TEMP%\flint-target` (to stay under
MAX_PATH):

    powershell -ExecutionPolicy Bypass -File build.ps1          # release build -> dist\Blink.exe
    powershell -ExecutionPolicy Bypass -File build.ps1 -Check   # type-check only

Settings are stored in `%APPDATA%\Blink\settings.json`.
