// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Pattern, line: a post on a plate copied into a row of three.
import type { StageTool } from '@slicerx/ui'

export const loop: StageTool = {
  id: 'pl',
  badge: {add: 0.55},
  css: ".sxs .pl-c{transform-box:fill-box;transform-origin:50% 100%}.sxs .pl-1{animation-name:pl-1}@keyframes pl-1{0%{opacity:0;scale:.3}15.7%{opacity:0;scale:.3}19.1%{opacity:1;scale:1.12}22.6%{scale:1}91.4%{opacity:1}97.1%{opacity:0}100%{opacity:0}}.sxs .pl-2{animation-name:pl-2}@keyframes pl-2{0%{opacity:0;scale:.3}27.9%{opacity:0;scale:.3}31.3%{opacity:1;scale:1.12}34.7%{scale:1}91.4%{opacity:1}97.1%{opacity:0}100%{opacity:0}}.sxs .pl-g{animation-name:pl-g}@keyframes pl-g{0%{opacity:0}4.3%{opacity:0}12.9%{opacity:1}91.4%{opacity:1}97.1%{opacity:0}100%{opacity:0}}",
  body: "<polygon class=\"s-f2 s-ol\" points=\"69.4,113.5 154.3,162.5 154.3,152 69.4,103\"/><polygon class=\"s-f3 s-ol\" points=\"208.9,131 154.3,162.5 154.3,152 208.9,120.5\"/><polygon class=\"s-f1 s-ol\" points=\"124,71.5 208.9,120.5 154.3,152 69.4,103\"/><g class=\"pl-g s-a\"><path class=\"s-n\" style=\"stroke:var(--stage-a2);stroke-width:1.4;stroke-dasharray:3 2.5\" d=\"M102.8 90.8l72.7 42\"/></g><path class=\"s-cy s-ol\" d=\"M102.4 82V94.3A6.4 3.7 0 0 0 115.2 94.3V82A6.4 3.7 0 0 1 102.4 82Z\"/><ellipse class=\"s-f1 s-ol\" cx=\"108.8\" cy=\"82\" rx=\"6.4\" ry=\"3.7\"/><g class=\"pl-c pl-1 s-a\"><path class=\"s-cya s-aol\" d=\"M132.8 99.5V111.8A6.4 3.7 0 0 0 145.6 111.8V99.5A6.4 3.7 0 0 1 132.8 99.5Z\"/><ellipse class=\"s-g1 s-aol\" cx=\"139.2\" cy=\"99.5\" rx=\"6.4\" ry=\"3.7\"/></g><g class=\"pl-c pl-2 s-a\"><path class=\"s-cya s-aol\" d=\"M163.1 117V129.3A6.4 3.7 0 0 0 175.9 129.3V117A6.4 3.7 0 0 1 163.1 117Z\"/><ellipse class=\"s-g1 s-aol\" cx=\"169.5\" cy=\"117\" rx=\"6.4\" ry=\"3.7\"/></g>",
}
