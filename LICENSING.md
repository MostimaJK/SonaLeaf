# SonaLeaf · 声页

SonaLeaf is an independently maintained Windows application derived from the [Anarlog community source at 8c7be97](https://github.com/fastrepl/anarlog/tree/8c7be9777c90b110ff74c883a9ef482df177adf1). Copyright (c) 2023-present Fastrepl, Inc. See [LICENSE](LICENSE) for the complete MIT notice. The upstream enterprise directory is excluded. Third-party dependencies and assets retain their own licenses.

## Upstream licensing notice

Anarlog is developed in a mixed-license monorepo. The community application and shared contracts remain open source under MIT, while source-visible enterprise components are commercially licensed.

This is path-based mixed licensing, not a choice between two licenses for the same file.

## License scope

| Path            | License                                                                                                                     |
| --------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `enterprise/**` | [Anarlog Enterprise Commercial License Notice](https://github.com/fastrepl/anarlog/blob/main/enterprise/LICENSE) and the applicable written agreement with Fastrepl, Inc. |
| Everything else | [MIT License](LICENSE), unless a nearer license or third-party notice says otherwise                                        |

The nearest license file controls. Moving code across the `enterprise/` boundary requires an explicit licensing review; a file does not keep its previous license merely because it was moved.

Public availability of enterprise source does not place it under MIT or make it open source. Access, evaluation, production use, modification, redistribution, support, warranty, and termination rights come only from a written agreement with Fastrepl, Inc. The commercial notice is a boundary marker, not a substitute for customer terms reviewed by counsel.

## MIT community layer

The MIT layer includes:

- the desktop, web, mobile, command-line, and community server applications;
- local meeting capture, transcription, storage, export, and sync clients;
- provider-neutral contracts, normalized events, behavior fixtures, and ingestion interfaces; and
- public APIs and SDKs required for independently developed clients and integrations.

The MIT layer must build and test without `enterprise/`. It must never import, depend on, generate from, or require a commercially licensed package. Shared contracts needed on both sides of the boundary belong in the MIT layer.

## Commercial enterprise layer

Commercial components live only in `enterprise/`. They may depend on MIT packages from this repository and may provide customer-hosted orchestration, meeting-capture services, administration, deployment, policy, or license enforcement.

Keeping both layers in one monorepo permits atomic contract changes and end-to-end tests. It does not change the dependency direction: enterprise may depend on MIT; MIT may not depend on enterprise. CI enforces that rule for Rust and JavaScript package manifests.

## Contributions

Contributions outside `enterprise/` must be distributable under MIT. Do not submit changes under `enterprise/` unless Fastrepl has confirmed the applicable contribution terms in writing. Public pull requests do not, by themselves, grant Fastrepl the additional rights needed to distribute a contribution commercially.

Never submit credentials, customer configuration, confidential material, or third-party code without compatible rights and complete provenance.

## Self-hosted licensing

Customer-hosted enterprise deployments should support signed, time-bounded or perpetual licenses that can be validated offline. They must not require an outbound licensing request after installation unless the customer explicitly enables one. Activation, enforcement, and signing-key material belong in `enterprise/`; public verification contracts may remain in the MIT layer when independently useful.

## Third-party provenance

Before third-party code or assets are incorporated into either layer:

1. Record the upstream repository, immutable revision, file paths, copyright holder, license, and whether the material was copied, modified, or used only as behavioral reference.
2. Preserve all required license, copyright, patent, trademark, modification, and NOTICE material in the delivered source or binary distribution.
3. Keep provenance records beside the consuming code and generate the distribution's third-party notices from those records.
4. Do not incorporate AGPL, GPL, SSPL, source-available, or unknown-license material without written legal approval.

Third-party components remain under their original licenses regardless of which Anarlog layer consumes them.


## Lucide interface icons

[Lucide](https://lucide.dev/) · lucide-static 1.96.0. SVG stroke weights and colors adjusted for GPUI.

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

---

The following Lucide icons are derived from the Feather project:

airplay, alert-circle, alert-octagon, alert-triangle, aperture, arrow-down-circle, arrow-down-left, arrow-down-right, arrow-down, arrow-left-circle, arrow-left, arrow-right-circle, arrow-right, arrow-up-circle, arrow-up-left, arrow-up-right, arrow-up, at-sign, calendar, cast, check, chevron-down, chevron-left, chevron-right, chevron-up, chevrons-down, chevrons-left, chevrons-right, chevrons-up, circle, clipboard, clock, code, columns, command, compass, corner-down-left, corner-down-right, corner-left-down, corner-left-up, corner-right-down, corner-right-up, corner-up-left, corner-up-right, crosshair, database, divide-circle, divide-square, dollar-sign, download, external-link, feather, frown, hash, headphones, help-circle, info, italic, key, layout, life-buoy, link-2, link, loader, lock, log-in, log-out, maximize, meh, minimize, minimize-2, minus-circle, minus-square, minus, monitor, moon, more-horizontal, more-vertical, move, music, navigation-2, navigation, octagon, pause-circle, percent, plus-circle, plus-square, plus, power, radio, rss, search, server, share, shopping-bag, sidebar, smartphone, smile, square, table-2, tablet, target, terminal, trash-2, trash, triangle, tv, type, upload, x-circle, x-octagon, x-square, x, zoom-in, zoom-out

The MIT License (MIT) (for the icons listed above)

Copyright (c) 2013-present Cole Bemis

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
