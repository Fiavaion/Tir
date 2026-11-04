# Research: details panel and menus (UX persona), 4 Nov

## Problems in the current code
- **Panel structure:**
  - `right_panel` (panels.rs:593) has Node and Project tabs, and `follow_selection` (:533) switches tabs on its own, so the panel jumps around.
  - The settings are a flat list behind a single "More settings" fold (:866-910), with no categories or search and no marker for changed values.
  - Reset and promote are opacity-0 until hovered (:980-1009).
  - ℹ toggles an inline label (:1022).
- **Single selection only:** `core.selected` holds one node, so there's no multi-edit and no copy or paste of settings.
- **Menus:**
  - The node menu (canvas.rs:940-1013) has Solo, Bypass, Mask, Set as output, Freeze, Show me and Remove. There's no Rename, Duplicate, Copy or Paste settings, or Reset node.
  - The empty-canvas menu (:901-931) has Add only.
  - There is no viewport context menu; the only `context_menu` call is canvas.rs:702.
  - There's no Play mode at all.
- **Masks:** the mask settings sit at the end of the settings list. The owner wants masks easier to use, with the mask shown in the viewport.

## How other apps do it
- **Unreal:** categories, Search Details, a reset arrow only on changed rows, Favourites, a property matrix for multi-select, and "Play From Here" in the viewport menu.
- **Houdini:** Revert to Defaults per row, Revert to Factory per node, Promote parameter.
- **Gaea:**
  - Reset node (Ctrl+R), Revert Node, Copy/Paste Settings;
  - right-click a value for Halve/Double/Min/Max;
  - flux markers showing recent values;
  - an Apply button on heavy nodes;
  - Expose plus Show Exposed.
- **Substance Designer:** Expose, with the name turning blue.
- **Blender:** Alt-drag edits every selected object, but people rarely find it.

## Spec
- **Header:** name, one-line help, family and id, and the 4 flags.
- **Search:** Ctrl+F or `/` focuses it, Esc clears it. It filters on label, help and synonyms, and opens the sections that match. Force a section open only when the search text changes.
- **Categories:** a new schema `group` field, falling back to Key and Other. Remember open or closed per node type. Key is always open.
- **Changed values:**
  - a dot and bold label when a value differs from the default;
  - the reset button appears only on changed rows and is always visible;
  - "Changed (n)" with Reset node, done as one undo step.
- **Row right-click menu:** Reset, Copy value, Paste value, Promote, Halve, Double, Help.
- **Favourites:** a ★ pins a setting to the top for that node type. Keep ⬆ for promote to project.
- **Later:** multi-select editing of the same node type, showing "mixed" values, as one undo step.
- **Per mode:**
  - Learning: Key settings and the lesson target, with larger help and no search.
  - Standard: adds search, favourites and reset, and shows the Project sliders section.
  - Advanced: adds Advanced, the slider editor, copy and paste, and ids.
- **Accessibility:** a name and unit on every control, Tab reaches everything, 24 px targets, changed state shown by text and not only colour, panel width remembered.

## Menus
- **Node:** Open settings, Rename, Solo, Output, Bypass, Freeze, Mask, Show mask, Duplicate, Copy settings, Paste settings, Reset node, Help, Remove.
- **Empty canvas:** Add, Paste node, Group, Frame all or selected, Auto-arrange, Undo, Redo.
- **Viewport:** Play here, Frame here, Look from here, Paint here, Add path point here, Copy world position, Show overlays, Reset camera.

## egui notes
- Set the panel's min and max width; keep the id "inspector".
- Give `CollapsingHeader` an `id_salt` made from the node type and section.
- Keep row ids built from node id plus param name.
- Remove the predicted-rect hover hack.
- Call `request_focus` once, not every frame. canvas.rs:905 does it every frame and steals focus.
- Stop cloning the node, schema and promoted list on every frame (:801, :805, :1055).
- Viewport context menu: open it only on a secondary click with no drag, so it doesn't fight orbit.
- Frame-harness tests live at panels.rs:1288+.
