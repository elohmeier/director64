# TODO

## Findus Geist: opening-scene compositor headroom

`LOGIN.DXR` (rainy opening scene, 10 FPS authored rain + 30 Hz idle ghosts)
passes the EPSON HB73 hardware pacing gate since `6926435` (render cost cut from
65.2 ms to 15.7–18.6 ms/redraw, 0 dropped service time, ≥97.8% window delivery),
but worker utilization remains 69–97% with thin headroom.

Remaining work:
- [ ] Add a portable cost regression for the `draw_bitmap` / Mask-ink hot path
  (`mise run test-performance` currently passes all 25 journeys without
  catching this hardware cost).
- [ ] Implement damage-rectangle redraws in the compositor: most of the ~39
  redraws/s only move the ghosts over unchanged full-stage layers.
