## Screenshots and bounded output

Capture the actual harness terminal when a screenshot is requested. Use the available desktop backend and the installed tools' current interface; window-manager syntax varies by version. Capture a readable window or region, check for overlays, and restore temporary focus or display changes. Do not draw a replacement terminal image.

CLI output is limited to 256 KiB per stream. Save a screenshot once in an explicitly mounted directory, request a download URL, and fetch the binary directly over HTTPS. Keep image data out of printed text and return the actual image artifact. On an older deployment without transfer URLs, use bounded native ranged reads; base64 adds about one third to the size, and connector argument limits may be smaller than SSMCP limits. Do not assume that a large CLI base64 string will fit in one tool call.
