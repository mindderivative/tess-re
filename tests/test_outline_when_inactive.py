"""`Window.outline_when_inactive` (0.6.14): the focus outline stays while the window is inactive (the default, as
always) or goes until it regains focus; headless, the window is always active, so this checks the property."""

import pytest

from tess_re import Window


def test_the_default_keeps_the_outline_as_it_always_did():
    assert Window(width=50, height=50).get("outline_when_inactive") is True


def test_it_is_set_read_and_validated():
    window = Window(width=50, height=50)
    window.set(outline_when_inactive=False)
    assert window.get("outline_when_inactive") is False
    window.set(outline_when_inactive=True)
    assert window.get("outline_when_inactive") is True
    with pytest.raises(ValueError):
        window.set(outline_when_inactive="no")
