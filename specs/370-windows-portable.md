# Windows portable library

## Goal

Provide an optional USB distribution with a new, empty library and preferences
next to the application. It must remain usable when Windows assigns a different
drive letter. It must not silently change the installed application's library or
preferences, or copy/delete external source files.

## Required behavior

- Opt in using a marker next to the executable; without the marker, retain the
  installed application's existing settings behavior.
- Store portable preferences beside the executable and provide an explicit
  portable library directory. Do not initialize a catalog over existing files.
- Store or safely relocate library-owned paths when the library root changes.
  Treat externally referenced SWF/EXE files and linked folders separately:
  moving the USB cannot make files stored elsewhere portable.
- Preserve catalog and files atomically, including failure/restart recovery;
  never rewrite arbitrary paths by string prefix or follow links outside the
  owned library. An unavailable original must not be deleted or replaced.
- Test moving the whole portable directory to a different root, including
  extracted audio, copied SWF/EXE, playlists, cues, covers and cache, plus
  missing external originals and interrupted operations.
- Clearly document WebView2, hardware preferences and removable drive safety.

## Current status

The experimental portable build initializes a new library and stores its last
canonical and supplied root paths in its database. When opened at a different
root, it transactionally updates track paths contained in the old library root;
external paths are unchanged. If quarantine recovery is pending, relocation is
refused rather than guessing how to restore files. Preferences are stored beside
the app. Tests cover a moved managed audio file, a copied source container,
an external original, pending quarantine and non-empty-catalog rejection.
The application warns when a portable import would retain a dependency on an
external SWF/EXE, and tests also cover reopening via a path alias before moving
the library again and retaining playlist membership.
Moving a real USB between computers, hardware routing and Tablist remain
unvalidated. Linked-folder paths and sources outside the library do not move.

## Single-file variant

A self-extracting Windows launcher embeds the UI, Tablist helper and project
license. It extracts to an isolated temporary directory on each run, launches
the application, waits for it, and relies on NSIS to clean up that directory.
The user explicitly chooses or creates a separate library; a newly created
library is marked portable. Existing libraries are not adopted. Preferences
remain per-user on the host computer, not embedded in the executable. Tablist
still requires the host's WebView2 Runtime. The temporary directory and
preferences do not imply an installation or automatic cleanup after a crash.
