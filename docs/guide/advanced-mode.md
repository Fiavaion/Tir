# Advanced mode

Advanced mode is Standard mode plus the tools for shaping a landscape by hand: groups, masks, the Outliner, painted masks and drawn paths. Switch to it with **View ▸ Mode ▸ Advanced**, or with the mode button at the right of the menu bar. Tír remembers the mode.

Everything here is measured in the real world: brush sizes and path widths in metres, heights in metres, angles in degrees. Every change is one step you can undo with ⌘Z.

## 1. Start from a preset

Any Recipe, Scene or project of your own can be the start of something new.

- In the start picker (File → Browse scenes…), press **Make my copy** on a Recipe or Scene card. Type in the search box or pick a chip to narrow the list. Tír makes an untitled copy for you, so the original is never changed.
- **File ▸ Save as My Preset…** keeps the project you are working on as a preset of your own, with a picture of it. It appears in the **My Presets** row of the start picker.

## 2. Groups

A group is a set of nodes that do one job together, such as "the mountains" or "the erosion". It keeps a big graph readable.

- **Make a group:** select some nodes on the canvas and press **⌘G**. **Shift+⌘G** ungroups them again.
- **Open a group:** double-click its name. The path at the top of the canvas leads back out.
- **Collapse a group** to one box. Its sliders still show on the box.
- **Rename or recolour** a group from its right-click menu.
- **Add a whole Scene as a group:** right-click the canvas, choose **Scenes…** and pick a Scene, a Recipe or one of My Presets. It arrives as one collapsed group. To run it on your own land, open it and choose which input takes "the land underneath".

Grouping never changes the terrain: a grouped graph cooks exactly the same as the same nodes without the group.

## 3. Masks on groups

A mask is a black-and-white map. A group with a mask changes the land only where the mask is white, and leaves it as it was where the mask is black.

- Right-click a group and choose **Mask this group…**, then pick where the mask comes from, such as a Height Select (high ground only) or a Slope Select (steep ground only). Right-click a single node and choose **Mask this node…** for the same on one node.
- Select the group to see its mask settings on the right:
  - **Strength:** how much of the group shows where the mask is white. 1 is all of it.
  - **Edge softness:** blurs the mask's edge over this many metres, so the change fades in instead of stopping at a line.
  - **Invert:** swaps black and white, so the group works everywhere except where it did before.
- **Cut out another group…** (in a group's right-click menu) makes this group leave alone the land another group changed, for dunes that stop where the mesas are.
- The viewport's **Mask** button shows the selected group's mask over the terrain.

A mask is a real **Layer With Mask** node inside the group. Open the group to see it: the land underneath goes in at A, the group's work at B, and the mask chooses between them.

Masks belong before the water. Put Rivers after a masked group, never inside it, or water could end up running uphill.

## 4. The Outliner

**View ▸ Outliner** opens a list of every group and node down the left.

- **Show** hides a group or node: it is left out of the terrain, as if bypassed, without changing its own settings. Click again to bring it back.
- **Solo** shows only that group's result (or that node) in the viewport. It is only a view and is not saved.
- **Lock** protects a group or node from changes by accident: its settings, wires and place cannot be changed until you unlock it. You can still look at it, show it, hide it and solo it.
- Under each **Path** node the Outliner lists its named paths, with how many points each has. Under each **Paint Mask** it lists the painted layer, with its name, its colour and how many strokes it holds. Click one to select it, ready to draw or paint.

## 5. The tool palette

In Advanced mode the right of the viewport has a tool palette. Hover a tool to see what it does and its key.

| Tool | Key | What it does |
|---|---|---|
| Select | V | The left button turns the view; nothing is painted or drawn |
| Paint | B | Drag on the terrain to paint the selected Paint Mask white |
| Erase | E | Drag to take paint away |
| Smooth | S | Drag to soften a mask's edges |
| Path | P | Click the terrain to add points to the selected Path; drag a point to move it |
| Shapes | H | Shown while a Shapes node is selected: click the terrain to add a shape; drag a shape or its handles to change it |
| Raise, Lower, Smooth, Flatten, Push | R, L, M, F, U | Shown while a Sculpt node is selected, in place of Paint, Erase, Smooth and Path: drag on the terrain to sculpt it |

- **[ and ]** make the brush smaller and larger. The brush size is saved with the project, so changing it is not an undo step, but the project counts as unsaved until you save it.
- The keys work when you are not typing in a box. With ⌘ or another key held they do their usual jobs (⌘S still saves).
- If you choose Paint, Erase or Smooth and no Paint Mask is selected, Tír selects the one you painted last. If the project has none yet, the palette offers to add one. Path works the same way.
- **Alt + drag** always turns the view, whichever tool you have. **Esc** cancels a stroke or a move.

## 6. Paint Mask

![A Paint Mask painted into an S, seen from above](../build/shots/paint-mask-top.png)

A **Paint Mask** node is a mask you paint by hand on the terrain, for "a forest here" or "no erosion in this valley".

1. Add a Paint Mask (from the node palette, or from the tool palette's offer).
2. Choose Paint (B) and drag on the terrain. The painted area shows in grey in the Mask view; the brush ring uses the layer's colour.
3. Set the brush in the panel at the top left: **Radius** in metres, **Strength**, **Hardness** and the **Edge** shape.
4. Wire the Paint Mask's output into any Mask pin, such as a masked group's.

Each stroke is one undo step. Strokes are kept as lines in metres, not pixels, so the mask stays sharp at any build size. Give each Paint Mask a **Layer name** and a **Colour** so several are easy to tell apart in the Outliner and by their brush rings.

## 7. Paths and Direction

![A ridge raised along an S-shaped path](../build/shots/path-s-ridge.png)

A **Path** node holds lines you draw on the terrain: "make a range run along here".

- Choose Path (P), then click the terrain to add points. A click on the line puts a new point into it.
- Drag a point to move it. **Alt + click** a point deletes it.
- The panel at the top left picks, adds, renames and deletes paths, and sets the chosen point's **Width** and **Height** in metres.
- **Wander** lets the line stray from where you drew it, in natural bends, up to about that many metres to either side; each **Seed** bends it a different way. At 0 the line is exactly as drawn. The ends stay where you put them, and everything the Path makes follows the wandered line, including the splines sent to Unreal.

A Path has three outputs:

- **Height:** a shape along the line, chosen by **Profile**: Ridge, Valley, Plateau or Channel. **Roughness** breaks up its edges so it never looks ruled.
- **Mask:** white along the path, fading over **Edge softness**.
- **Direction:** which way the line runs, as a reddish-purple wire. Wire it into Fractal Noise, Ridged Noise, Billow, Cells, Warp or Mountain, and set **Stretch**, and their features line up along your paths. **Direction reach** sets how far to the sides the paths still steer the land.

![Peaks combed along two drawn ranges](../build/shots/guided-range-steered.png)

The Guided Range Scene uses all three: two drawn ranges that meet at a pass, with ridged peaks combed along the lines.

## 8. Shapes

A **Shapes** node holds simple forms you place on the terrain to start from: "a big hill here, a crater there".

- Select a Shapes node and the Shapes editor is on; the tool palette shows **Shapes (H)**. Select (V) puts the editor away so the left button turns the view; Shapes (H) brings it back.
- The panel at the top left chooses the kind a click adds: **Sphere**, **Cone**, **Box**, **Cylinder**, **Wedge** or **Ring**. Click the terrain to add one there, standing on the ground under the click.
- Click a shape to select it, and drag it to move it. The selected shape has handles: drag the dot at the end of its length or at its side to make it longer or wider, the knob on the stalk above its centre to raise it (or, below zero, dig it in), and the ring beyond the length to turn it.
- **Alt + click** a shape, or press **Delete** with a shape selected, to delete it. With no shape selected, Delete deletes the node as usual.
- Each shape meets the ground in one of four ways, chosen in the panel: **Add** puts its height on top of the ground; **Raise to**, **Lower to** and **Flatten** raise, lower or set the ground to the shape standing on its **Foot level**, which follows the ground when you drag the shape.
- In the details panel, **Add shape** adds one of the chosen kind at the centre of the map, and the sliders set the selected shape's **East** and **North** position, size, height, turn, edge and more, all in metres and degrees, so you can place and shape it with the keyboard alone.

Each add, move, resize, turn, delete or slider change is one undo step.

## 9. Sculpt

A **Sculpt** node shapes the ground wired into it by hand, with brush strokes: "build this ridge up, dig a hollow here, push that spur over".

- Select a Sculpt node and its brush is on; the tool palette shows its five tools. **Raise (R)** builds the ground up and **Lower (L)** digs it down, by the **Amount** in metres at the brush centre. **Smooth (M)** softens it, **Flatten (F)** levels it to the height where you press, and **Push (U)** carries the ground along as you drag, like liquify. Select (V) or **Esc** puts the brush away; any of the five brings it back.
- Drag on the terrain to sculpt. Hold **Ctrl** (⌘ on a Mac) to swap Raise and Lower for that stroke, and **Shift** to smooth. A press that does not move is a dab, except for Push, which needs a drag.
- Set the brush in the panel at the top left: **Size** in metres (**[** and **]** change it too), **Amount** for Raise and Lower or **Strength** for the others, **Softness** and the **Fade** shape. The brush is not part of the project, so changing it is not an undo step.
- While you drag, the terrain recooks roughly; the full cook follows when you let go. **Esc** during a stroke cancels it.

Each stroke is one undo step. Strokes are kept as lines in metres, like a Paint Mask's, so they stay sharp at any build size. To sculpt over a heavy graph without recooking it all, use **Bake to image** first.

## 10. Bake to image

**Bake to image** (in a node's right-click menu, and a button in its details panel, for any node with a height output) freezes that node's height into a 16-bit picture in the project's `assets` folder, named `baked-<node>-<n>.png`. Tír cooks it at the project's build size in the background; the status line shows it, and **Esc** stops it without writing anything. If you change anything above the node while it bakes, the bake is dropped and the status line asks you to bake again. Then, as one undo step, an **Image In** reading the picture over the whole map (its Black and White heights set to the lowest and highest height baked) and an empty **Sculpt** node take over the node's height wires, and the Sculpt node is selected, ready to paint. The nodes above stay as they were but no longer feed anything, so painting does not recook them. Wires from the node's other outputs, such as Flow, stay where they were. If the node was the output, Sculpt becomes the output. Undo brings the old wiring back; the picture stays in `assets`. A node inside a group cannot be baked: take it out of the group first.

## 11. Advanced lessons

Two lessons practise these tools. They are built into the app: open the picker (**File ▸ Browse scenes…**), scroll to **Advanced lessons** at the end, and follow the lesson in the right panel. The picker lists them in Advanced and Learning mode, not in Standard mode, which shows no lessons. Tír opens a copy in Documents/Tir/Lessons, so your changes never touch the original.

- **Mask a group** (`mask-a-group.tir`): an Erosion group masked by height. You open its mask from the Outliner, move where it applies, soften its edge, invert it, and predict what bypassing the erosion does.
- **Draw a range** (`draw-a-range.tir`): a range raised along one drawn line. You bend the line with the Path tool, roughen the crest, comb the peaks along it with Stretch, and predict what a Plateau profile does.
