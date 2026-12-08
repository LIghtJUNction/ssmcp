# SSMCP promotional film

A 36-second bilingual film introduces SSMCP as a self-hosted MCP aggregation gateway and shows its relationship with p2mcp. Its visual language combines continuous point-cloud morphs, layered interface planes and short blur-to-sharp text reveals from [Motion Skills](https://github.com/LIghtJUNction/motion-skills).

## Reproduce the film

Requirements: Node.js 20 or newer, FFmpeg, DejaVu Sans and Noto Sans CJK SC. The only Node dependency is the locked `@napi-rs/canvas` package. The renderer uses system fonts. Set `CJK_FONT_PATH` if Noto Sans CJK is installed at a nonstandard location. `FONT_PATH` can override the Latin font.

From this directory:

```sh
npm ci
npm run contact
npm run soundtrack
npm run render -- --audio dist/soundtrack.wav --output dist/ssmcp-promo.mp4
npm run render -- --poster 33.2 --output dist/ssmcp-poster.png
```

The default video is 1920 × 1080, 60 fps, H.264 with `yuv420p`, AAC stereo and fast-start metadata. Audio is optional. Frames stream directly to FFmpeg. A hosted runtime may provide the same canvas package through `CODEX_PRIMARY_RUNTIME_NODE_MODULES`.

For a lighter preview:

```sh
npm run render -- --width 960 --height 540 --fps 30 --audio dist/soundtrack.wav --output dist/preview.mp4
```

For a small inline-player derivative that retains 1080p60:

```sh
ffmpeg -i dist/ssmcp-promo.mp4 -c:v libx264 -preset slow -crf 24 -maxrate 1900k -bufsize 3800k -pix_fmt yuv420p -c:a aac -b:a 128k -movflags +faststart dist/ssmcp-readme.mp4
```

Check the rendered file size against the attachment upload limit. Keep the full-quality master as a downloadable Release asset.

## Edit the content

`film.mjs` supplies the renderer with product copy, shot timing and the S-shaped monogram. `storyboard.json` documents the shot inventory. Update both when changing the film. `vendor/` contains the generic motion modules, whose point identities and animation rules remain independent of SSMCP copy.

Time is expressed in absolute seconds. Rendering a frame directly produces the same composition as evaluating that time in the complete video. The contact sheet samples ten frames, including the principal layouts and the final product card. It complements a full-speed playback review.

## Publish and verify

Keep source, the lockfile and license notices in Git. `dist/` and generated video, audio and raster files are ignored. Upload the master MP4, poster and SHA-256 manifest as Release assets. For the GitHub README player, upload the small derivative as a GitHub attachment and place its resulting `https://github.com/user-attachments/assets/...` URL on a separate line. Add a separate link to the full-resolution Release asset.

Before publishing, inspect the sharp Chinese captions, the busiest morph, the tilted panels and the ending. Play the complete compressed video to check motion continuity and reading time. After publishing, verify that the actual README player loads and plays, then verify the Release download and checksum.

## Product evidence and credits

The [claim–evidence map](CLAIMS.md) links the film's product statements to the current documentation and explains their scope. [Attribution](ATTRIBUTION.md) records the Motion Skills source revision and retained MIT license. The original score is synthesized from oscillators and deterministic noise.
