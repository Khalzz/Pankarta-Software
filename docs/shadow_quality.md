# Shadow quality: why edges look stepped, and how to set `Shadows`

The sun's shadows come from shadow maps: pictures of the scene's depth, taken from the sun. Each map pixel (a *texel*) covers a square patch of the world. A shadow's edge can only move in whole texels, so wherever a texel looks bigger than a screen pixel, the edge shows as a staircase.

Every engine that uses cascaded shadow maps has this; it's the default technique in Unity, Godot, and Unreal without virtual shadow maps. They hide it three ways:

1. **Smaller texels**: more resolution, or maps that cover less ground.
2. **A fade wider than the steps**: if an edge fades over two texels or more, a one-texel step disappears inside the fade.
3. **Temporal AA**: noisy edges (`ShadowFilter::Scattered`) get averaged over several frames. The engine has no TAA yet, so this one isn't available.

## How big a texel is

There are `cascades` maps, all `resolution` texels wide:

- The first map reaches `near` meters from the camera.
- The last reaches `distance`.
- Each map reaches the same number of times farther than the one before.
- Each map is a square 2.5 × its reach wide: its reach in every direction around the camera, plus a quarter more on each side so it can be kept between frames.

So one texel of a map is:

```
texel = 2.5 × reach / resolution
```

On a 1080p screen with a typical field of view, one screen pixel is about **1.3 mm wide per meter of distance**. Where a texel is wider than that, its steps can show.

## How wide the fade is

An edge fades over whichever is wider:

- `softness` texels, at most 3;
- `blur` meters.

If `blur` would be more than 3 texels of a map, that map is skipped and the next, coarser one is used instead. So `blur` decides how fine a map gets used at all:

> With `blur` set, no map with texels finer than `blur / 3` is ever read.

For example, `blur = 0.05` with 4 maps of 4096 over 40 m skips the first three maps. Everything is drawn from the last one, which has 24 mm texels and a 5 cm fade. It looks smooth everywhere, but nothing is sharper than that. At 2048 the same map has 49 mm texels, and a 5 cm fade is only one texel, so the steps come back.

## The walking example's preset (`BEST_SHADOWS`)

4096 texels, softness 2, blur 1.5 cm, 4 maps, nearest 0.5 m, 40 m.

| map | reaches | texel | used? | fade either way |
|---|---|---|---|---|
| 1 | 0.5 m | 0.3 mm | no, finer than 5 mm | n/a |
| 2 | 2.2 m | 1.3 mm | no | n/a |
| 3 | 9.3 m | 5.7 mm | yes, up to 9.3 m | 1.5 cm (2.6 texels) |
| 4 | 40 m | 24 mm | yes, 9.3 to 40 m | 2 texels (about 5 cm) |

Every edge fades over at least 2 texels, so the steps stay inside the fade. Edges within 9 m are crisp (1.5 cm), and farther ones are softer, where they're also smaller on screen.

The cost is memory. Each 4096 map takes 64 MB, and the engine keeps two (the map it reads, and the cached still casters), so four maps use 512 MB of video memory. On a lower-end GPU, use 2048 with `blur` about 0.03 m: fewer maps get skipped, and the last map's 49 mm texels then fade over 2 texels thanks to `softness` 2.

## What's left

- **The sun close to the horizon.** A texel is stretched along the ground by the angle, so the steps get longer in that direction than the table says. Only more resolution helps.
- **Maps also cover the ground behind the camera.** Each map is a square around the camera, so the same map stays valid when the camera turns, which keeps edges from shimmering and lets still casters be cached. Fitting maps to the view only would give about 1.5–2× finer texels, but edges would shimmer while turning and the cache would be redrawn every time the camera turned. Engines that do this need TAA to hide the shimmer.
- **Screen-pixel jaggies** on very sharp, far edges. TAA would fix these.

## Small details close up

A surface is kept from shadowing itself by pushing the shadow test a little off it, and that push is measured in texels of the map it reads: about 1.5 texels along its normal, and 1.5 texels of its slope toward the sun (half a texel from the shadow pass's slope bias, one from the reading shader). In a coarse map that's several millimeters, about the size of the small parts of something seen up close, like a cockpit's bezels, rails and panel edges: their shadows come out smudged.

So what's seen up close needs to be in a fine map. Keep it inside the first map's reach (`near`): a cockpit's panels are 0.6 to 1 m from the eye, so `near = 1.0` puts all of them in the first map. With 4096 texels that's 0.6 mm texels, and 1.2 mm at 2048. Making `near` much bigger than what's close makes the first map coarser again.
