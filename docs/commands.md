# Commands

Generated from the command catalogue by `cargo xtask parity`; do not edit.
Every menu item, shortcut and toolbar button runs one of these (see
`crates/engine/src/commands.rs` and `crates/ui-egui/src/app/commands.rs`).
Run them with `peekture-cli run` (document commands) or over the control channel.

| Menu | Command | Id | Shortcut | Parameters |
|---|---|---|---|---|
| Arrange | Bring to Front | `object.bringToFront` |  | `{"ids":[id]=selection}` |
| Arrange | Send to Back | `object.sendToBack` |  | `{"ids":[id]=selection}` |
| Edit | Cut | `edit.cut` | Ctrl+X | `{}` |
| Edit | Copy | `edit.copy` | Ctrl+C | `{}` |
| Edit | Copy All | `edit.copyAll` | Ctrl+Shift+C | `{}` |
| Edit | Paste | `edit.paste` | Ctrl+V | `{}` |
| Edit | Grab Text | `edit.grabText` |  | `{}` |
| Edit | Editor Settings | `edit.preferences` |  | `{}` |
| Edit | Undo | `edit.undo` | Ctrl+Z | `{}` |
| Edit | Redo | `edit.redo` | Ctrl+Y, Ctrl+Shift+Z | `{}` |
| Edit | Revert to Original | `edit.revert` |  | `{}` |
| Edit | Duplicate | `edit.duplicate` |  | `{"ids":[id]=selection}` |
| Edit | Delete | `edit.delete` | Del | `{"ids":[id]=selection}` |
| Edit | Select All | `edit.selectAll` | Ctrl+A | `{}` |
| Edit | Deselect All | `edit.deselectAll` | Ctrl+D | `{}` |
| File | Open… (dialog) | `file.open` | Ctrl+O | `{"path":"file"}` |
| File | Recover… (dialog) | `file.recover` |  | `{"discard":bool=false}` |
| File | Save (dialog) | `file.save` | Ctrl+S | `{}` |
| File | Save As… (dialog) | `file.saveAs` | Ctrl+Shift+S | `{"path":"file.peekture"}` |
| File | Rename (dialog) | `file.rename` | F2 | `{"name":"new name"}` |
| File | Duplicate | `file.duplicate` | Ctrl+Shift+D | `{}` |
| File | Move to Recycle Bin | `file.moveToRecycleBin` | Ctrl+Del | `{}` |
| File | Export… (dialog) | `file.export` |  | `{"path":"file.png\|jpg\|bmp\|…"}` |
| File | Exit Peekture | `file.exit` | Alt+F4 | `{"discard":bool=false}` |
| File/Import | Import to Library… (dialog) | `file.importToLibrary` |  | `{"paths":["file"]}` |
| File/New | New Image… (dialog) | `file.newImage` | Ctrl+N | `{"width":px=last,"height":px=last,"color":"#RRGGBBAA"=last}` |
| File/New | New Capture | `file.newCapture` |  | `{"mode":"AllInOne\|Region\|Window\|Fullscreen\|Scrolling\|Panoramic\|GrabText"=settings}` |
| File/New | New from Clipboard | `file.newFromClipboard` | Ctrl+Shift+N | `{}` |
| Help | Keyboard Shortcuts… | `help.shortcuts` |  | `{}` |
| Help | Check for Updates… | `help.checkForUpdates` |  | `{}` |
| Help | About Peekture | `help.about` |  | `{}` |
| Image | Smart Redact | `image.smartRedact` |  | `{}` |
| Image | Flatten | `image.flatten` | Ctrl+T | `{"ids":[id]=selection}` |
| Image | Flatten All | `image.flattenAll` | Ctrl+Shift+T | `{}` |
| Image | Trim | `image.trim` |  | `{}` |
| Image | Crop (dialog) | `image.crop` |  | `{"x":px,"y":px,"width":px,"height":px} (removes the objects outside; those reaching out are cut off at the edge)` |
| Image | Resize Image (dialog) | `image.resize` |  | `{"width":px?,"height":px?} (one side keeps the aspect ratio)` |
| Image | Canvas Size (dialog) | `image.canvasSize` |  | `{"left":px=0,"top":px=0,"right":px=0,"bottom":px=0} (negative removes, with the objects outside; those reaching out are cut off at the edge)` |
| Image/Rotate | Rotate | `image.rotate` |  | `{"direction":"right\|left\|180"="right"}` |
| Image/Rotate | Flip Horizontal | `image.flipHorizontal` |  | `{}` |
| Image/Rotate | Flip Vertical | `image.flipVertical` |  | `{}` |
| Image/Tools | Select Tool | `tool.select` |  | `{"tool":"Arrow\|Text\|Callout\|Shape\|…"}` |
| Share | Library Folder | `share.libraryFolder` |  | `{}` |
| View | Zoom In | `view.zoomIn` | Ctrl++ | `{}` |
| View | Zoom Out | `view.zoomOut` | Ctrl+- | `{}` |
| View | Zoom to Fit | `view.zoomToFit` | Ctrl+0 | `{}` |
| View | Actual Size | `view.actualSize` | Ctrl+1 | `{"percent":5..1600=100}` |
| View | Effects | `view.effects` |  | `{}` |
| View | Properties | `view.properties` |  | `{}` |
| View | Side Bar | `view.sideBar` |  | `{"show":bool=toggle}` |
| View | Switch to Library | `view.library` |  | `{}` |
| View | Recent Captures | `view.recentCaptures` |  | `{"show":bool=toggle}` |
| View | Toolbar Labels | `view.toolbarLabels` |  | `{"show":bool=toggle}` |
| View | Theme | `view.theme` |  | `{"theme":"light\|dark\|system"}` |
| (scripts only) | Close (dialog) | `file.close` | Ctrl+W | `{"index":n=active,"discard":bool=false}` |
| (scripts only) | Switch Capture | `file.switchTo` |  | `{"index":n}` |
| (scripts only) | Redact | `image.redact` |  | `{"emails":bool,"phones":bool,"cards":bool,"ips":bool,"urls":bool,"addresses":bool,"text":"custom text"}` |
| (scripts only) | Switch to Editor | `view.editor` |  | `{}` |
| (scripts only) | Customize Toolbar… | `toolbar.customize` |  | `{}` |
| (scripts only) | Update Now | `help.installUpdate` |  | `{}` |
| (scripts only) | List Commands | `app.commands` |  | `{}` |
| (scripts only) | Select | `edit.select` |  | `{"ids":[id]}` |
| (scripts only) | Cut Out | `image.cutOut` |  | `{"vertical":bool=false,"from":px,"to":px,"seam":"straight\|fade\|tear\|sharktooth\|wave\|saw"=straight,"seed":int?}` |
| (scripts only) | Lift Selection | `image.liftSelection` |  | `{"shape":"rectangle\|ellipse\|polygon"=rectangle,"x":px,"y":px,"width":px,"height":px (for a polygon instead: "points":[[x,y],…]),"fill":"transparent\|auto"=transparent} (that part becomes a movable object)` |
| (scripts only) | Add Object | `object.add` |  | `{"kind":{"Arrow":{"a":{"x":0,"y":0},"b":{"x":9,"y":9}}}\|…,"style":{…}=tool default}` |
| (scripts only) | Change Style | `object.setStyle` |  | `{"ids":[id]=selection,"style":{"stroke":{"r":255,"g":0,"b":0,"a":255},…}}` |
| (scripts only) | Move | `object.move` |  | `{"ids":[id]=selection,"dx":px=0,"dy":px=0}` |
| (scripts only) | Add Effect | `effects.add` |  | `{"effect":{"Border":{"width":4,"color":{…}}}\|"Grayscale"\|…}` |
| (scripts only) | Remove Effect | `effects.remove` |  | `{"index":n}` |
| (scripts only) | Remove All Effects | `effects.clear` |  | `{}` |
| (scripts only) | Document Info | `doc.info` |  | `{}` |
