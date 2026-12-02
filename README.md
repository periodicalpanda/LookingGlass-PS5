# Looking Glass for PS5 — American McGee's Alice on a jailbroken PS5

An unofficial **PlayStation 5 homebrew port of American McGee's Alice (2011 rerelease)**, built on
[Looking Glass](https://github.com/looking-glass-project/LookingGlass), the open-source Rust
re-remaster of the game. It runs the game's own data in a newly written engine, with a Vulkan
renderer, DualSense input and PS5 audio added for the console.

> **Status: boots and runs on a PS5; early testing.** The title starts and plays on a console
> (tested on firmware 9.40 ). Limited testing so far shows the game looking the same as on
> PC, but the whole campaign has not been played through on the console. Expect rough edges and
> report what you find in the [issues](../../issues).

**No game data, Sony software or keys are included.** You need your own copy of the game's data.
*American McGee's Alice belongs to EA.* This port is not affiliated with or endorsed by EA, the
Looking Glass project or Sony Interactive Entertainment. Running homebrew needs a modified console,
which may void its warranty or breach the platform's terms of service. See [Licensing](#licensing)
and [LEGAL.md](LEGAL.md).

## What you get

- The Looking Glass engine on PS5: all **39 campaign visits** of the 2011 game, saves, chapter
  replay and settings, with the original artwork, models, music and voices from your game files.
- **DualSense controls** mapped onto the engine's XInput layout, so every binding and menu works as
  it does on PC.
- **PS5 title package** with its own home-screen art (`pic0`/`pic1`) and theme music (`snd0`).
- **Fidelity fixes** in this fork, found by reverse-engineering the original game and comparing
  against recordings of the PC original (see [Fidelity work](#fidelity-work)).

## Requirements

| | |
| --- | --- |
| Console | A PS5 that runs homebrew (tested on firmware 9.40) |
| Tools | ShadowMountPlus (so the home screen shows the title) |
| Game data | The English 2011 data set with `pak0.pk3`, i.e. your own `Alice1/bin/base` folder |
| Build PC | Arch Linux, native or in WSL2 (`wsl --install archlinux`), about 10 minutes for the one-time setup |

## Build

```bash
bash ps5/tools/setup-wsl-stack.sh      # once: packages, Rust nightly, the PS5 stack and RADV
bash ps5/build.sh                      # builds the title into ps5/dist/PPSA99641/
```

The build stack is [mihawk-99](https://github.com/mihawk-99)'s: [PS5_Vulkan](https://github.com/mihawk-99/PS5_Vulkan)
(RADV for the PS5, built from [PS5_Mesa](https://github.com/mihawk-99/PS5_Mesa)),
[PS5_VulkanTemplate](https://github.com/mihawk-99/PS5_VulkanTemplate) and the
[PS5_PayloadSDK](https://github.com/mihawk-99/PS5_PayloadSDK) fork.

The branch to build is **`ps5-port`** (the PS5 port plus the fidelity fixes).

## Install

1. Copy `ps5/dist/PPSA99641/` to the console as `/data/homebrew/PPSA99641/`.
2. Copy your game's `Alice1/bin/base` folder into it, so it becomes
   `/data/homebrew/PPSA99641/Alice1/bin/base/`. Settings and saves are written to `private/` there.
3. Launch **Looking Glass** from the home screen (let ShadowMountPlus rescan if the tile is missing).

## How the port works

| Part | Where | What |
| --- | --- | --- |
| Renderer | `vendor/miniquad/src/graphics/vulkan/` | A Vulkan backend for miniquad, replacing OpenGL. The game's GLSL ES shaders are translated to SPIR-V at run time with [naga](https://github.com/gfx-rs/wgpu/tree/trunk/naga). On Linux, `MINIQUAD_BACKEND=vulkan` selects it, where it matches the OpenGL output (97–99% of pixels bit-identical on the maps tested). |
| PS5 platform | `vendor/miniquad/src/native/ps5.rs` | Vulkan from the statically linked RADV, presentation through `VK_KHR_display` (renders at 1920x1080, scaled to the display), DualSense polling. Console services come from PS5_VulkanTemplate's `platform.c` (MIT), in `native/ps5c/`. |
| Input | `src/input.rs` | DualSense translated to the engine's XInput layout. |
| Audio | `vendor/cpal/src/host/null/` | On the PS5, cpal's fallback host plays through the console's 48 kHz output; rodio is unchanged. |
| Title | `ps5/build.sh`, `ps5/link-title.sh`, `ps5/sce_sys/` | Cargo uses `link-title.sh` as its linker: PS5_Vulkan's RADV link recipe, a check that refuses imports that would be null at run time, then the signed `eboot.bin` and the title folder. |
| std glue | `vendor/ps5-std-rt/` | From [neokuze/ps5-rust](https://github.com/neokuze/ps5-rust), one change (see its `PS5_PORT.md`). |

Smaller engine changes: the few direct OpenGL calls go through backend-neutral miniquad hooks,
co-op TLS uses rustls instead of OpenSSL, and on the console the game starts in its title folder.

## Fidelity work

This fork also corrects behaviour against the original game. Native behaviour is recovered from
`alice.exe`, `fgamex86.dll` and `cgamex86.dll` with Ghidra and live memory inspection, then checked
against recordings of the PC original. Only native behaviour is restored; nothing is guessed. So far:

- **Enemy and boss AI:** Magma Man pathing and death, the Duchess fight (dodge, bite, afterimage
  trail), the Centipede boss (native think-tick AI, larva essence drops) and the Centipede's Sanctum
  cutscene and tunnel slide, plus the Queen's sphere toss effects.
- **Effects and lighting:** the native essence-pickup light path, dynamic lights, `inwardsphere`
  particles and boss effects.
- **Presentation:** launch splash showing the American McGee's Alice title art, and the PS5 package art.

Findings are written up in the project notes. Known gaps remain in cutscene staging, effects and
some enemy behaviour; see the engine's [known issues](docs/KNOWN_ISSUES.md).

## Upstream

Looking Glass is developed at [looking-glass-project/LookingGlass](https://github.com/looking-glass-project/LookingGlass);
its full documentation (installation, controls, saves, co-op, validation) is under [`docs/`](docs/).
Fixes that are not specific to the PS5 are intended to go upstream as separate pull requests. This
fork keeps the PS5 platform and crash-fix work to itself.

The Windows build of the engine, its guided setup and the original project README describe the PC
experience; this README covers the PS5 port.

## Contributing

Bug reports with a console log, the firmware and loader versions and the level you were in are the
most useful. For engine changes see [CONTRIBUTING.md](CONTRIBUTING.md). Never commit or share game
data (pk3 files, extracted assets) or build output.

## Licensing

Looking Glass and this port's changes are MIT ([LICENSE-MIT](LICENSE-MIT)). Vendored crates keep
their own licences (miniquad, macroquad, cpal: MIT/Apache-2.0; `platform.c`: MIT;
`vendor/ps5-std-rt`: GPL-3.0-or-later).

**A built `eboot.bin` links GPL-3.0 code** (ps5-std-rt, the payload SDK's startup code, PS5_Vulkan's
RADV build). A distributed build is therefore GPL-3.0, and its complete source must be offered with
it, including the exact revisions of PS5_Vulkan, PS5_Mesa and PS5_PayloadSDK it was built from. Full
table in [ps5/LICENSING.md](ps5/LICENSING.md).

Original game assets and trademarks belong to EA and the respective rights holders and are not
included; see [LEGAL.md](LEGAL.md).
