# GPS Tag card art

Five challenge fronts, Stranded and the shared back are vector recreations of the supplied “Card progress” designs. New Me, Dowsing, the three labelled backs and the black badge panel are additions based on the original illustrator's work.

- [Examples](examples/) contains complete SVGs with sample copy. The six original fronts have outlined lettering to preserve the layout without needing the source fonts.
- [Card Studio assets](gps-tag-art/assets/) contains the reusable fronts with the type heading, symbol and frame. The rest of the face is reserved for live text. All files use the same 5:7 proportions and contain no embedded bitmaps.
- [Template settings](gps-tag-art/pack.toml) and [sample cards](gps-tag-art/cards.toml) form a standalone Card Studio pack. Import the pack ZIP from Card Studio or copy the whole `gps-tag-art` folder into the configured packs directory. It is disabled by default. The sample values are for checking the designs, with no reward or price tuning.

## Changing the artwork

Choose the challenge template and set the card's front image for its category. Tourist is the default. All six categories use the same back so the next draw stays a mystery. Set any template's back image to `assets/back_shared.svg` for the original unlabelled design.

The challenge examples hide the category and title regions to preserve the illustrated layout. The symbol identifies the category and the instructions describe the task. Remove either key from `hide_regions` to show its label. Curse and power-up templates use the category line for a short audience hint. Keep it consistent with the targeting or usage rule.

All three templates use the lower-right panel for the `badge` region. Card Studio derives the reward, rarity or price from the card. Use an override for combined rewards such as `$40 + Curse`. The panel stays black when the badge is empty. The curse channel chip sits separately at the lower left so it can follow the game's channel settings.

The live text uses system fonts and can wrap differently from the outlined examples. Check long instructions and custom badges in the Studio preview.

Each SVG is self-contained. The ribbons, symbol and printed heading are separate from the sample wording. The backs separate the street map, pin, GPS Tag logo and deck label.
