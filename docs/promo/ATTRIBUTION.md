# Motion Skills attribution

The three JavaScript modules in `vendor/` and the deterministic ambient score in `soundtrack.mjs` are adapted from [LIghtJUNction/motion-skills](https://github.com/LIghtJUNction/motion-skills), commit `b003ab778a229b08fa49533a2808ac8ba5f2d53c`. The original MIT license is retained in `vendor/LICENSE.motion-skills`.

`film.mjs` contains the SSMCP-specific narrative, geometry, typography and composition. The renderer follows the upstream stream-to-FFmpeg approach. Fonts are system resources and are not included in the repository. The soundtrack is synthesized from deterministic oscillators and noise, with no downloaded samples or third-party recordings.
