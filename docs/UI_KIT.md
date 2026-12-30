# UI kit

[`crates/ui-kit`](../crates/ui-kit) is the pieces every page is built from. It knows nothing of
games, so any part and any game can use it.

| Piece | What it's for |
|---|---|
| `alert`, `error_note`, `error_text`, `failure` | How a failure reads. A refusal is shown as the server worded it |
| `Confirm` | A button that asks before it acts |
| `Switch` | Something that's on or off |
| `SideDrawer` | A drawer that pulls out from the side of the screen |
| `Photo` | A photo that fills the screen when it's tapped |
| `Edit`, `SaveButton`, `Unsaved` | A form that knows what in it hasn't been saved |
| `hydrated`, `ClientOnly` | For what only the browser can show |

It has two features, as every part does: `ssr` for the server and `hydrate` for the browser.
