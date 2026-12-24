"""`Window.snapshot` and `snapshot_pages` from inside a callback that runs under
`Window.advance` or `Window.simulate` (they used to raise `RuntimeError: Already
borrowed`), and what a snapshot taken there leaves behind."""

from tess_re import Window

RED = (255, 0, 0, 255)


def boxed_window():
    window = Window(width=80, height=50)
    # The box starts in the corner and is half the window wide.
    window.root.set(padding=0)
    box = window.create("box", width="50%", height=20, fill=RED)
    window.root.add_child(box)
    return window, box


def take(window, box, shots):
    shots.append(window.snapshot(scale=1.0))
    shots.extend(window.snapshot_pages(box, 20, scale=1.0))


def assert_pictures(shots):
    (rgba, width, height), (page, page_width, page_height) = shots
    assert (width, height) == (80, 50)
    assert len(rgba) == 80 * 50 * 4
    assert tuple(rgba[:4]) == RED
    assert (page_width, page_height) == (40, 20)
    assert len(page) == 40 * 20 * 4
    assert tuple(page[:4]) == RED


def test_snapshot_from_a_timer_during_advance():
    window, box = boxed_window()
    shots = []
    window.after(1, lambda: take(window, box, shots))
    window.advance(16)
    assert_pictures(shots)


def test_snapshot_from_a_listener_during_simulate():
    window, box = boxed_window()
    shots = []
    box.on("click", lambda e: take(window, box, shots))
    window.simulate("click", node=box)
    assert_pictures(shots)


def test_a_snapshot_at_another_size_does_not_move_what_the_click_releases_on():
    # At a width of 20 the box is 10 wide and the pointer, at x=20, is off it.
    window, box = boxed_window()
    shots, clicks = [], []
    box.on("pointer_down", lambda e: shots.append(window.snapshot(width=20)))
    box.on("click", lambda e: clicks.append(box.get("layout_width")))
    window.simulate("click", node=box)
    assert [(shot[1], shot[2]) for shot in shots] == [(20, 50)]
    assert clicks == [40.0]


def frames(snap):
    window, box = boxed_window()
    shots = []

    def look(*_):
        if snap:
            take(window, box, shots)
            window.snapshot(width=20, height=30, scale=2.0)

    # Pins the clock first, so both windows animate over the same times.
    window.advance(0)
    box.on("click", look)
    box.animate("opacity", 0.2, 100, on_complete=look)
    window.every(30, look)
    seen = []
    for _ in range(5):
        window.advance(25)
        window.simulate("click", node=box)
        seen.append((window.snapshot(), box.get("layout_width")))
    assert bool(shots) == snap
    return seen


def test_snapshots_inside_callbacks_leave_the_following_frames_alone():
    assert frames(snap=True) == frames(snap=False)


def rows(snap):
    window = Window(width=80, height=50)
    built, refused = [], []

    def materialize(index):
        if snap:
            try:
                window.snapshot()
            except RuntimeError as error:
                refused.append(str(error))
        built.append(index)
        return window.create("box", fill=(60 * index, 0, 0, 255))

    rows_list = window.create("virtual_list", item_count=4, item_extent=10.0,
                              materialize=materialize, width=80, height=40)
    window.root.add_child(rows_list)
    window.advance(0)
    assert sorted(set(built)) == [0, 1, 2, 3]
    assert bool(refused) == snap
    assert all("already taking a snapshot" in message for message in refused)
    return len(rows_list.children()), window.snapshot()


def test_materialize_taking_a_snapshot_neither_recurses_nor_doubles_rows():
    assert rows(snap=True) == rows(snap=False)
