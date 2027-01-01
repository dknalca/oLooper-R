# 040 — Waveform

## Scope

DJ-style waveform for the loaded track: scrolling display under a fixed
playhead, loop-region overlay, click-to-seek. Data comes from a backend peak
computation; rendering is canvas-only (no audio decoding per frame).

## User-visible behavior

1. Loading a track computes peaks once (backend); the waveform appears with
   the track name in the upper-left corner, loop region shaded, and a fixed
   center playhead.
2. During playback the waveform scrolls; position display stays in sync
   (normally polled at 4 Hz, faster while sharing the audio-dialog stream;
   UI interpolates between polls — spec 330).
3. Click (or tap) on the waveform seeks there; looping continues per the
   enabled flag. When Loop controls are expanded, dragging either loop edge
   adjusts that boundary and applies it on pointer release. AUTO loop changes
   update the shaded region.
4. Tracks shorter than the view window render whole; longer tracks render a
   ~30 s window around the position.
5. The waveform occupies a compact upper section; the transport, cue, loop,
   and slot controls form a band immediately below it. The remaining height
   is reserved for the loop library. The 0.6.0 cover/import/ALL layout proposal
   is specified in [140 — Library Layout and All Collection](140-library-layout-060.md).
6. Selecting a track loads playback first. Waveform analysis starts after a
   short idle delay, is cancelled when another track is selected, and must not
   delay selection or playback controls.
7. Waveform peaks reuse the PCM buffer decoded by the player. A track switch
   must not reread or decode the same audio file solely for waveform display.
8. Contention-free protocol: the request first tries the persistent disk
   cache (no engine lock at all on a hit). On a miss it clones the player's
   `Arc<LoopBuffer>` under a short read lock, releases the lock immediately,
   and computes peaks off-lock. Each miss captures path + load generation before
   compute admission, without retaining PCM while waiting. It rechecks after
   admission, at bounded nonblocking scan checkpoints and before storage/return,
   discarding obsolete work (`"track changed …"` error). The scan never holds an
   audio-state lock while traversing PCM; contended checkpoints do not wait for
   writers. Check opportunities and cancellation limits are specified in
   [340](340-cooperative-waveform-cancellation.md).
9. Paint at most 30 frames per second during playback and skip unchanged paused
   frames and hidden documents. Position interpolation respects playback speed.
   Round physical canvas dimensions before comparing them to avoid repeated
    backing-buffer allocation at fractional display scale factors.
10. Stop scheduling frames when paused with no pending invalidation, when the
    document is hidden or when the idle-cover overlay is fully visible. Redraw
    on return, resize and visual changes without suspending native playback.
    Reuse bounded in-memory peak resolutions by native load generation, not
    general catalog refresh; see [300](300-lightweight-derived-ui.md).

## Slint

Slint shows the full-track peaks as a 4,096 × 96 image under the transport
overlays. The artwork worker rasterizes one half and mirrors it, preserving
the RGBA pixels for both accelerated and software rendering. With
`OLOOPER_TIMING=1`, `wave-peaks-start` → `wave-peaks-ready` measures peak
retrieval (cache or calculation), and `wave-peaks-ready` →
`wave-raster-ready` measures CPU image preparation. `wave-published` marks
the later UI update rather than the GPU draw.

## Supported inputs

- Any `player_load`-compatible file. Peak requests carry a bucket count
  derived from canvas width (capped server-side).

## Outputs

- `waveform_peaks { peaks: f32[0..1] per bucket, duration_ms }`.

## Failure behavior

- Undecodable file → waveform area shows the loader error, player unaffected.
- Absurd bucket counts clamped (64–8192); no allocation on demand.

## Persistence behavior

- Peaks are cached under the selected library's `.olooper-cache/waveforms/`
  directory. Cache keys include canonical path, file size, modification time,
  bucket count, and decoder/cache algorithm version, so replacing a track or
  changing decoded PCM normalization invalidates its prior waveform.
- Cache entries are derived data only, written atomically and capped by the
  existing bucket limit. Every request logs one `[olooper:metrics]` line
  with lookup/compute/store durations, lock waits, bucket count, audio
  shape, and cache hit/miss. The UI shows `Generating waveform…` while a
  miss computes. Missing, corrupt, or unwritable cache entries fall
  back to peak computation without affecting playback or source audio.

## Platform considerations

- Pure computation, no OS APIs. Canvas 2D everywhere; devicePixelRatio aware.

## Security implications

- Same read caps as playback (512 MiB). Output is aggregate floats only.

## Acceptance criteria

- [x] Extracted loop shows shaped waveform (not flat, not noise) with loop
  overlay; playhead advances; scroll follows.
- [x] Click seeks within ±1 bucket of the target; loop wrap keeps shading.
- [x] Unit tests: synthetic WAV yields exact expected buckets; invalid input
  errors; bucket clamp holds.
- [x] No per-frame decode: peaks computed once per path+bucket-count.

## Non-goals

- Multiresolution/frequency-colored waveform, beat markers, stems view,
  pinch-zoom (fixed window + full-track fallback only).
