# Portable Windows library root

The opt-in Windows portable distribution uses an explicit marker next to the
executable and a new `Library` folder. Portable preferences live alongside it.
The installed app and other catalogs do not opt in implicitly.

A portable catalog stores its last canonical and originally supplied roots in
SQLite settings. On opening at a different root, a transaction updates track
paths lexically contained within those roots and updates both root values.
External paths are left untouched. If quarantine recovery is pending, relocation
fails closed rather than changing the catalog or guessing where to restore files.

This preserves schema compatibility without changing other catalogs. It does
not make external SWF/EXE files or linked folders portable: import by extracting
or copying sources, and keep source files with the library. Disconnecting a USB
while the application is open can interrupt writes and is not supported.
