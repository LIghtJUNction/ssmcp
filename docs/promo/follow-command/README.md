# Follow the command

> Historical source. The user rejected the entire `promo-follow-command-v2` film, and it is no longer used in either project README. The [replacement film and review records](../config-to-infrastructure-v3/) are maintained separately.

A 36-second SSMCP product film made with [Motion Skills](https://github.com/LIghtJUNction/motion-skills). It follows one request through an explicitly mounted resource tree, into a real remote CLI call, and back to its caller. The README uses a separate nine-second loop; the complete film carries the original stereo score.

## Visual argument

The resource names become broad printed ribbons. Their ordering survives the convergence into a single resource tree. The address `/_hosts/light/bash` becomes three successive spaces, so the camera movement follows an actual resource path. An observed call supplies the result in the centre of the film. The same output word returns intact. A final `!bash` to `/bash` punctuation change illustrates an explicit CLI mount.

Black, warm white and lime keep selection readable across metallic lettering, printed surfaces and two-tone typography. Detailed command text receives a stable reading interval. The moving abstractions are illustrations; the command and its returned values are observed evidence.

| Time | Picture | Motion Skills role |
| --- | --- | --- |
| 0–4 s | Cursor and dimensional SSMCP wordmark | Typographic arrival and protected reading |
| 4–9 s | MCP, CLI, FILES and SKILLS fold into ordered ribbons | Representation Flow |
| 9–14 s | Travel through the actual mounted address | Spatial Interface Motion |
| 14–21 s | A remote call and its observed output | Readable typographic evidence |
| 21–26 s | The output returns as one coherent word | Representation Flow |
| 26–31 s | `!bash` becomes the mounted path `/bash` | Figure-ground Inversion |
| 31–36 s | A cursor resolves the final identity | Typographic mask and identity handoff |

The score shares semantic event IDs with the picture. Resource entrances have distinct pitches; the command/result passage withdraws the drum pattern; the return answers the request motif. Music, effects and ambience remain separately editable. There is no narration or third-party audio recording.

## Evidence and scope

Product documentation was checked at commit `6c2a7b41ec1bdfb1035ed7df84c2cc71631675aa`. The following call was made through the live SSMCP Standalone `shell` tool on the selected `light` device:

```text
call /_hosts/light/bash bash {"args":["-lc","printf SSMCP"]}
```

The result was:

```json
{"exitCode":0,"stderr":"","stdout":"SSMCP"}
```

The film retypes this input and output for legibility. It is not a recording of a terminal interface, and its editorial timing is not a latency measurement.

| Claim | Evidence | Scope |
| --- | --- | --- |
| Tools, files and skills can share a resource tree | [Configuration and Meta MCP](../../../README.md#configuration-reference) | Resources are explicitly configured; the film does not imply automatic publication of every local resource. |
| A caller selects a connected device and path | [Resource access](../../access.md) and the observed `/_hosts/light/bash` call | The selected device and mount were discovered before use. |
| A mounted CLI returns output and an exit code | The live call above and [CLI mounts](../../../README.md#configuration-reference) | `printf SSMCP` is the demonstrated operation. No throughput or broad reliability claim is inferred. |
| `"/bash" = "!bash"` is an explicit mount mapping | [Configuration reference](../../../README.md#configuration-reference) | The type transformation illustrates configuration syntax. |

## Reproduce

Requirements: Node.js 20 or newer, Python 3, FFmpeg/FFprobe, DejaVu Sans Mono, an Arial-compatible sans font, and Chromium. Three.js and Playwright are locked in `package-lock.json`; Python audio dependencies are pinned in `score-requirements.txt`.

```sh
npm ci
python3 -m pip install -r score-requirements.txt
npx playwright install chromium
python3 produce.py
```

Set `CHROMIUM_PATH` to use an installed Chromium executable. The renderer otherwise uses Playwright's headless Chromium. It serves only the local production directory on a loopback address, seeks an explicit time, captures each frame, and closes the browser after rendering.

`produce.py` creates these files under ignored `output/`:

- `ssmcp-follow-command-v2.mp4`: 1920 × 1080, 30 fps, 36 seconds, H.264 `yuv420p`, AAC stereo, fast-start metadata.
- `ssmcp-follow-command-v2.gif`: 1024 × 576, 18 fps, nine seconds, infinite loop, 128-colour palette.
- `ssmcp-follow-command-v2-poster.png`: a static view of the closing identity.
- `ssmcp-follow-command-v2-manifest.json`: byte sizes, SHA-256 hashes and stream metadata.
- `audio/`: independently editable music, effects and ambience WAV stems.

The scene uses one explicit clock. `plan.json` records the shared semantic events, observed evidence and reading windows. `scene.mjs` implements the actual geometry, typography and preview edit. Changes to the plan alone do not redesign the scene. Rendering is frame-addressable; browser, font and encoder versions can affect the exact encoded bytes.

For focused visual work:

```sh
node render.mjs --width 1280 --stills 5.8,11.5,18.7,22.6,27.5,33.4 --output output/stills/frame.mp4
node render.mjs --width 960 --fps 15 --output output/rough.mp4
```

`QA.json` records the actual delivery checks and their scope. Encoded-frame inspection, signal measurements, normal-speed viewing and listening are separate review methods. Pending listening or playback review must not be described as completed by a numeric check.

## Publish the README preview

Keep source, the dependency lock and text reports in Git. Generated film, GIF, poster and audio belong in versioned GitHub Release assets. Publish the assets before updating either README locale, and use the asset URLs returned by the release API.

The README image uses `width="100%"` and links to the full sound-enabled MP4. Keep a separate text link to the film and this source directory. Use a fixed release tag, descriptive alt text, and a static-poster link. Check the uploaded size/digest, GIF decoding, actual rendered README markup, desktop/mobile layout and the loop seam.

## Credits

Art direction follows Motion Skills' product-specific director, Representation Flow, Spatial Interface Motion, Figure-ground Inversion, Soft Type Reveals, Motion Sound Design, Motion Soundtrack and GitHub GIF Gallery. The consulted master revision was `db721e45f2fc686349c8b742f0d714a09fba6967`; no demonstration film or audio was reused.

Three.js and Playwright are MIT-licensed dependencies. The dimensional type uses Three.js' bundled Helvetiker font and its accompanying licence from `three/examples/fonts/LICENSE`. Two-dimensional text uses system fonts. The scene code, score and editorial construction were authored for this SSMCP film.
