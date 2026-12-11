# Clipboard

`app.clipboard` reads and writes the compositor's clipboard and primary selection in **any format** (an
image, a list of files, text), tells the app when either changes, and needs **no keyboard focus**, so a bar
or an overlay can use it. It talks to the compositor's data-control protocol (`ext_data_control_v1`, which
KWin has, else `zwlr_data_control_v1`, which sway has) on a connection of its own. Only the first seat is
used.

`Window.read_clipboard()` and `write_clipboard(text)` keep their signatures and results: text only (see
[Events and input](events-and-input.md#clipboard)). Where the app's `app.clipboard` connection works
(`supported()` is not `None`), they and the copy, cut and paste of text inputs use it too, so one app has one
clipboard connection and a text it wrote reads back at once; where it does not (X11, no data-control
protocol), they use the older path (`arboard`) as before. A text write offers `text/plain;charset=utf-8` and
`text/plain`, never the password hint, so it counts for 64 MiB in all (about 32 MiB of text). A read takes the
first of `text/plain;charset=utf-8`, `text/plain`, `UTF8_STRING` on offer, and gives `None` for anything
else, for text that is not UTF-8, and for more than 64 MiB. The connection is the newest live `App`'s. Use
`app.clipboard` for anything else.

```python
from tess_re import App

app = App()
clip = app.clipboard

print(clip.supported())            # "ext-data-control-v1", "zwlr-data-control-v1" or None
print(clip.mimes())                # ["text/plain;charset=utf-8", "text/plain", ...]
png = clip.read("image/png")       # bytes, or None

clip.write({
    "image/png": png_bytes,
    "text/plain;charset=utf-8": b"a screenshot",
})
```

Nothing is started at import or by `app.clipboard` itself: the clipboard connection starts the first time you
call `supported()`, `mimes`, `read`, `write` or `clear`, or register a `clipboard_changed` handler. Where
there is no Wayland display, or the compositor has no data-control protocol, `supported()` is `None`, `mimes`
is empty, and `read` returns `None`, `write` returns `False` and `clear` does nothing. Runtime conditions
never raise.

## Reading

**`read(mime, primary=False, timeout=0.5, serial=None) -> bytes | None`**

`mime` is one of the types `mimes()` lists. `primary=True` reads the primary selection (select to copy,
middle-click to paste) instead of the clipboard. The call waits at most `timeout` seconds (never more than
30) for the owner to hand over the data, with the GIL released and without holding up anything else, and
returns `None` when the clipboard is unsupported, nothing is selected, `mime` is not offered, the owner does
not finish in time (an owner that never answers costs the full timeout, and no more), or the data is more
than **64 MiB**. An empty string of data is `b""`; `None` always means "no data".

**`mimes(primary=False) -> list[str]`** lists what is on offer now. It reads no data, does not wait, and is
how you decide whether to read at all. **`serial(primary=False) -> int`** is the number of the selection
now; it changes whenever the selection does.

## Writing

**`write(items, primary=False) -> bool`** offers every entry of `items` (MIME type to `bytes`) as **one**
selection, so a paste target can pick the best format it understands. A second write replaces the first
at once (a read after it never reaches the previous owner).
**`clear(primary=False)`** empties the selection, whoever set it.

A write only offers these types; anything else makes the whole write return `False` and offers nothing:

| Type | For |
| --- | --- |
| `image/png` | an image |
| `text/plain;charset=utf-8` | text |
| `text/plain` | text, for targets that ask for the plain name |
| `text/uri-list` | files (`file:///...` lines) |
| `x-kde-passwordManagerHint` | mark an entry secret (below) |

At most 8 types and **64 MiB** in all. The names compare without regard to case and go on the wire in the
spelling above. `write` returns `False` as well when the clipboard is unsupported, when `primary=True` and
the compositor has no primary selection, or when the compositor does not answer within two seconds (the
request is then withdrawn: `False` means it was not applied, or, only if the clipboard thread was already
past that check, applied late). It raises `ValueError` only when `items` is not a `dict` of `str` to
`bytes`.

**What a write offers lives in your process.** It is gone when the app exits, and when another client takes
the clipboard, unless a clipboard manager copied it in between (Klipper does on KDE). Keep the app running
if the data has to stay pasteable.

### Marking a secret

A password manager, or any app copying a secret, adds `x-kde-passwordManagerHint` with the value `b"secret"`
to the same write:

```python
clip.write({"text/plain;charset=utf-8": password, "x-kde-passwordManagerHint": b"secret"})
```

Clipboard managers and history tools that follow the convention then skip the entry. The engine only offers
the type; what to mark is the app's decision.

## The change event

```python
def changed(event):
    if event.own:                      # we called write() or clear() for it
        return
    if "x-kde-passwordManagerHint" in event.mimes:
        return                         # a secret: do not read, do not store
    if "image/png" in event.mimes:
        # read_event binds the read to this event's selection: None if it has changed since
        data = app.clipboard.read_event(event, "image/png")
        if data is not None:
            ...                        # None: gone, replaced, too big or too slow

app.on("clipboard_changed", changed)
```

`app.on("clipboard_changed", handler)` calls `handler(event)` (or `handler()`) from the loop, in `run()`,
each time the clipboard or the primary selection changes, **whoever changed it**, this app included.
`event` has four attributes and no more:

| Attribute | Meaning |
| --- | --- |
| `mimes` | the types now on offer, in the owner's order (empty: the selection was cleared); at most 64, names over 255 bytes dropped |
| `primary` | `True` for the primary selection |
| `own` | `True` when this app called `write` or `clear` for it (see below) |
| `serial` | names this selection: a read that passes it is refused if the selection has changed since |

**The event never carries data.** That is the point: the app looks at the types first, above all for
`x-kde-passwordManagerHint`, and reads (or does not) with `read`. The selection that was already there when
the connection started is not a change; read it with `mimes()`.

### Reading what the event described

The event is delivered a moment after the change, and another program can copy again in between: a
password manager that copies a secret right after an ordinary copy would otherwise make a `read` take the
secret while the app believes it checked the ordinary one. **In a handler, read with
`read_event(event, mime, timeout=0.5)`**: it always binds the read to the event's `serial` and `primary`, so the
clipboard thread refuses (`None`) if the selection is not the one the event described. A plain `read`
without a `serial` can read a selection the app never checked. `read_event` raises `TypeError` for anything
that is not the `ClipboardEvent` the handler got. Outside a handler, take `serial(primary)` **before**
`mimes(primary)` and pass it to `read(serial=...)`.

One handler per event; `off("clipboard_changed")` removes it; a handler that raises is logged and the loop
goes on. Changes that arrive while no `run()` is going wait (the last 16) and reach the handler when the
loop next runs, which is why the example above uses `read_event`: by then the selection may have changed.

**`own` is "this app called `write` or `clear`", nothing more.** It is set by the call itself, so no other
program can make an event claim it. It does not say whose content is selected now: the compositor's echo of
a write is only the first announcement after it, and only if it lists the types just written (an offer has
no owner identity in data-control); any other announcement is reported as another client's. If another
client's selection with exactly the same types was taken for the echo, our source's cancellation ends the
doubt: the app is told of that selection then, and a read never returns this app's bytes once the source
was cancelled. A selection another client makes at the same moment as a `write` can follow it as an
ordinary event. An app that must
know what is on the clipboard reads it (with `serial`) instead of inferring it from `own`.

`app.simulate("clipboard_changed", mimes=[...], primary=False, own=False, serial=0)` calls the handler with
such an event and touches no clipboard, so tests need no compositor.

## Privacy and limits

- The change event carries types only (above).
- **Clipboard content is never logged**, at any log level, and never appears in an exception message, a
  panic message or a `repr`.
- A read is bounded in time (default 0.5 s, at most 30 s) and size (64 MiB). A write is bounded in formats
  (the five above), count (8) and size (64 MiB). An owner that never answers cannot hang the app, and a
  paste target that stops reading cannot hang the clipboard thread: a send gives up after two seconds
  without progress, or 20 seconds in all.
- The data you write is held in memory by your process only while it is the selection: another client
  replacing it, a new `write` and `clear` free it at once. The one format a paste in progress is reading is
  the exception: a receiver that reads slowly can keep that one format alive for up to 20 seconds more,
  and those bytes (a secret among them) are not zeroized when freed.
- At most 8 pastes of what you wrote are served at once, for the whole process. A program that asks for
  your data eight times and never reads the pipes can make further pastes come back empty until its
  requests time out (2 seconds each without progress). The limit is process-wide, not per `App`.
- If the clipboard thread cannot start (no display, no data-control protocol), that failure is kept: the
  clipboard stays unsupported until the app is restarted.
- `x-kde-passwordManagerHint` must be exactly `b"secret"` (the KDE convention); a write with another
  value for it is refused (`False`).
- Offers a client announces without selecting them stay allocated until the compositor destroys them
  (at most 64 names of 255 bytes each); the engine does not destroy them early.
- **Type names are text another program chose.** They are bounded (64 per selection, 255 bytes each) and
  names with control characters are dropped, but they are not trusted: do not build a path, a command or a
  log line from one without checking it. `read` only ever asks the owner for a name its offer listed.
- `own` means "this app called `write` or `clear`", never "the content is ours": see above.
- A `write` or `clear` that is not answered within two seconds returns `False` (or nothing) and is
  withdrawn: if the clipboard thread has not started it by then it never does.

Threads: `app.clipboard` belongs to the thread that made the `App`, like the `App`; the `Clipboard` object it
returns may be handed to any thread (a blocking call releases the GIL). The handler always runs on the loop's
thread. Wrong-type arguments follow Python's binding rules: `write` raises `ValueError` for a bad `items`;
a non-`str` `mime` to `read` raises `TypeError`.
