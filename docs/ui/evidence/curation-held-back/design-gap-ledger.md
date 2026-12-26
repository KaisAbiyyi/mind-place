# Held-back suggestions: design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (v1 revision 2). The guide was not edited.

Screens touched: Constellation review screen (`src/ui2/constellation/review.ts`, `types.ts`) and the EN and ID catalogs. No new destination, color, size, spacing or control style.

| capability | person's job | class (section 5) | destination (section 6) | pattern used | needs owner review (y/n) |
| --- | --- | --- | --- | --- | --- |
| Suggestions left out because they overlap with a forgotten chat | Know, before accepting, that some suggestions will not be saved, and that the rest is unaffected. | Warning | Constellation (in-page review view with Back) | One warning `createUi2Banner`, placed where the existing left-out notice sits. It gives a count and a general reason, never a title or key. When nothing else is left, it says so; Accept is disabled and Discard stays available. | y (new wording in EN and ID) |

Evidence, synthetic data only, from `node scripts/ui2-wp05a-visual.mjs --held-back`, in light and dark, EN and ID, wide, laptop and narrow:

- `held-back-{light,dark}-{en,id}-{wide,laptop,narrow}.png`: a package where the rest is still published
- `held-back-all-{light,dark}-{en,id}-{wide,laptop,narrow}.png`: a draft with nothing left to accept

Technical strings visible in default view: none.

Accessibility: the banner is static text and changes no focus order; the live screen-reader pass is `NOT_RUN`.

Deviations from the guide: none.
