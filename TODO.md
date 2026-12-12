# TODO

## Findus Geist: opening-scene compositor headroom

`LOGIN.DXR` (rainy opening scene, 10 FPS authored rain + 30 Hz idle ghosts)
passes the EPSON HB73 hardware pacing gate since `6926435` (render cost cut from
65.2 ms to 15.7–18.6 ms/redraw, 0 dropped service time, ≥97.8% window delivery),
but worker utilization remains 69–97% with thin headroom.

Remaining work:
- [x] Add a portable cost regression for the `draw_bitmap` / Mask-ink hot path
  (`tests/native/test_mask_ink_work.c`, `runtime/compositor/compositor.h`
  counters + `src/director64/validate/render_work.py` fallback gate, and
  `mask-ink-fallback` / `disabled-damage-rects` mutation oracles in
  `tools/validation/mutations.py`).
- [x] Implement damage-rectangle redraws in the compositor
  (`runtime/compositor/compositor_damage.h` + `compositor.c` clipped disjoint
  damage passes; ~14–16x fewer bitmap/Mask9 pixels on ghost-only redraws).
- [ ] Re-measure Findus Geist `LOGIN.DXR` worker utilization on the EPSON HB73
  hardware target when available.
