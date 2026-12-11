# Windows dark menu

On Windows, replace the native light menu bar with a Slint toolbar using the
application palette. Preserve the existing library/import and playback actions,
their enabled conditions, and direct access to preferences, audio, MIDI, and
shortcuts. macOS and other platforms keep their native menu. Menu popups should
remain keyboard-focusable and dismissible using Slint's popup behavior.

Windows builds generate the platform-specific Slint source in Cargo's build
directory, copying embedded icons there. The checked-in source remains the
single source for the native menu on other platforms. Test both compilation and
the existing Slint regression suite; native GUI appearance and keyboard behavior
still need interactive validation.
