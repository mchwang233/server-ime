"""Platform-owned key, focus, composition and UI state lifecycle; no GI needed."""
import time
from .events import log_event  # operation, error code and class only; never input
from .port import Candidate, Conversion, DisplayConversion, InputContext

SHIFT, CONTROL, ALT = 1, 4, 8
SUPER, HYPER, META, RELEASE = 1 << 26, 1 << 27, 1 << 28, 1 << 30
MOD3, MOD4, MOD5 = 1 << 5, 1 << 6, 1 << 7
SHORTCUT = CONTROL | ALT | MOD3 | MOD4 | MOD5 | SUPER | HYPER | META
BACKSPACE, TAB, RETURN, ESCAPE = 0xFF08, 0xFF09, 0xFF0D, 0xFF1B
HOME, LEFT, UP, RIGHT, DOWN = 0xFF50, 0xFF51, 0xFF52, 0xFF53, 0xFF54
PAGE_UP, PAGE_DOWN, END, DELETE, KP_ENTER = 0xFF55, 0xFF56, 0xFF57, 0xFFFF, 0xFF8D
DIRECT_PURPOSES = {2, 3, 4, 8, 9}  # digits, number, phone, password, PIN
SENSITIVE_PURPOSES = {8, 9}
MAX_COMPOSITION = 256
MAX_CANDIDATES = 200
FAILURE_LOG_INTERVAL = 60.0  # seconds; the same failure on every key is logged once a minute


class Controller:
    def __init__(self, session, context_id, publish, commit, page_size=5):
        if not 1 <= page_size <= 9:
            raise ValueError("page_size must be 1..9")
        self.session, self.context_id = session, context_id
        self.publish, self.commit = publish, commit
        self.page_size = page_size
        self.focused = self.enabled = False
        self.mode = "zh"
        self.context = InputContext()
        self.composition, self.cursor = "", 0
        self.conversion = Conversion("", 0)
        self.selected, self.revision, self.error = 0, 0, ""
        self._failure, self._failure_logged_at = None, 0.0
        self.closed = False
        self.cursor_rect = None
        self.custom_panel = False
        self.display_convert = None  # Only the composition root can install the native adapter.

    @property
    def blocked(self):
        return self.context.private or self.context.purpose in DIRECT_PURPOSES

    @property
    def active(self):
        return self.enabled and self.focused and not self.closed

    def snapshot(self, *, _display=False):
        page_start = self.selected // self.page_size * self.page_size
        blocked = self.blocked
        visible = self.active and not blocked and self.mode == "zh"
        if not visible:
            candidates = []
        elif _display and type(self.conversion) is DisplayConversion:
            candidates = self.conversion
        else:
            # The public API gives callers independent mutable rows.
            candidates = [{"id": c.id, "text": c.text, "annotation": c.annotation, "index": i}
                          for i, c in enumerate(self.conversion.candidates)]
        return {
            "schema_version": 1, "context_id": self.context_id,
            "revision": self.revision, "focused": self.focused,
            "enabled": self.enabled, "mode": self.mode,
            "purpose": self.context.purpose, "hints": self.context.hints,
            "private": self.context.private, "direct_input": blocked,
            "backend": self.session.backend_id,
            "deterministic": self.session.deterministic,
            "error": self.error,
            "cursor_rect": self.cursor_rect.copy() if self.cursor_rect is not None else None,
            "preedit": {"text": self.conversion.preedit if visible else "",
                        "cursor": self.conversion.cursor if visible else 0,
                        "visible": bool(visible and self.composition)},
            "candidate_visible": bool(visible and self.conversion.candidates),
            "literal_digits": bool(visible and self.conversion.literal_digits),
            "selected_index": self.selected, "page_start": page_start,
            "page_size": self.page_size,
            "page_count": (len(self.conversion.candidates) + self.page_size - 1) // self.page_size,
            "status": "测试后端" if self.session.deterministic else "中文输入",
            "candidates": candidates,
        }

    def publication(self):
        """Only the product's custom IBus publisher accepts prepared arrays."""
        if self.custom_panel and type(self.conversion) is DisplayConversion:
            return self.snapshot(_display=True)
        return self.snapshot()

    def backend_failed(self, op, exc):
        """Log a failed engine call (rate limited) and return the error state."""
        failure = (op, getattr(exc, "code", None), type(exc).__name__)
        now = time.monotonic()
        if failure != self._failure or now - self._failure_logged_at >= FAILURE_LOG_INTERVAL:
            log_event("backend_failed", op=op, code=failure[1] or "-", type=failure[2])
            self._failure, self._failure_logged_at = failure, now
        return f"backend-{op}-failed"

    def emit(self):
        self.revision += 1
        self.publish(self.publication())

    def clear(self):
        self.composition, self.cursor = "", 0
        self.conversion, self.selected = Conversion("", 0), 0
        try:
            self.session.reset()
        except Exception as exc:
            self.error = self.backend_failed("reset", exc)

    def focus_in(self):
        self.clear()
        self.focused = True
        self.emit()

    def focus_out(self):
        self.focused = False
        self.cursor_rect = None
        self.clear()
        self.emit()

    def set_cursor_location(self, x, y, width, height):
        """IBus absolute screen coordinates; unknown position stays null."""
        rect = {"x": int(x), "y": int(y), "width": max(0, int(width)),
                "height": max(0, int(height)), "coordinate_space": "screen"}
        if rect != self.cursor_rect:
            self.cursor_rect = rect
            self.emit()

    def enable(self):
        self.enabled = True
        self.clear()
        self.emit()

    def disable(self):
        self.enabled = False
        self.clear()
        self.emit()

    def reset(self):
        self.clear()
        self.emit()

    def set_content_type(self, purpose, hints):
        context = InputContext(purpose, hints, purpose in SENSITIVE_PURPOSES)
        if context != self.context:
            self.clear()
        self.context = context
        try:
            self.session.set_context(context)
        except Exception as exc:
            self.error = self.backend_failed("context", exc)
            self.clear()
        self.emit()

    @staticmethod
    def _validated_rows(candidates):
        # Detach mutable foreign rows and enforce the ordinary v1 contract.
        ids, rows = set(), []
        for row in candidates:
            if type(row) is not Candidate:
                row = Candidate(row.id, row.text, row.annotation)
            cid, text, annotation = row
            if (not isinstance(cid, str) or not cid or cid in ids or not isinstance(text, str)
                    or not text or not isinstance(annotation, str)):
                raise ValueError("invalid candidate ids or text")
            ids.add(cid)
            rows.append(row)
        return tuple(rows)

    def convert(self):
        if not self.composition:
            self.clear()
            self.emit()
            return
        try:
            prepared = self.custom_panel and self.display_convert is not None
            if prepared:
                result = self.display_convert(self.composition, self.cursor, DisplayConversion.from_native)
            else:
                result = self.session.convert(self.composition, self.cursor)
            if not isinstance(result.preedit, str):
                raise ValueError("invalid conversion")
            if type(result.cursor) is not int or not 0 <= result.cursor <= len(result.preedit) or len(result.candidates) > MAX_CANDIDATES:
                raise ValueError("invalid cursor or candidate count")
            literal_digits = getattr(result, 'literal_digits', False)
            if type(literal_digits) is not bool:
                raise ValueError("invalid digit policy")
            if prepared and type(result) is DisplayConversion:
                self.conversion = result
            else:
                rows = self._validated_rows(result.candidates)
                self.conversion = Conversion(result.preedit, result.cursor, rows, literal_digits)
            if self.error:
                log_event("backend_recovered", after=self.error)
                self._failure = None
            self.selected, self.error = 0, ""
        except Exception as exc:
            # Preserve already consumed characters for raw Return/Space commit.
            self.conversion = Conversion(self.composition, self.cursor)
            self.selected, self.error = 0, self.backend_failed("convert", exc)
        self.emit()

    def set_mode(self, mode, revision=None):
        if mode not in {"zh", "en"} or not self.allowed(revision):
            return False
        self.mode = mode
        self.clear()
        self.emit()
        return True

    def allowed(self, revision=None):
        return self.active and not self.blocked and (revision is None or revision == self.revision)

    def move(self, delta, page=False, revision=None):
        if not self.allowed(revision) or not self.conversion.candidates:
            return False
        self.selected = max(0, min(len(self.conversion.candidates) - 1,
                                   self.selected + delta * (self.page_size if page else 1)))
        self.emit()
        return True

    def select(self, candidate_id, revision=None):
        if not self.allowed(revision) or candidate_id not in {c.id for c in self.conversion.candidates}:
            return False
        try:
            result = self.session.select(candidate_id)
            if (not isinstance(result.commit, str)
                    or not isinstance(result.remaining, str)
                    or len(result.remaining) > MAX_COMPOSITION
                    or type(result.cursor) is not int or not 0 <= result.cursor <= len(result.remaining)):
                raise ValueError("invalid selection")
        except Exception as exc:
            self.error = self.backend_failed("select", exc)
            self.emit()
            return False
        self.composition, self.cursor = result.remaining, result.cursor
        if result.commit:
            self.commit(result.commit)
        self.convert()
        return True

    def commit_raw(self):
        text = self.composition
        self.clear()
        if text:
            self.commit(text)
        self.emit()

    def key(self, keyval, keycode, state):
        # Return False to IBus; do not also call forward_key_event (would duplicate keys).
        if state & RELEASE or not self.active or self.blocked:
            return False
        if keyval == 32 and state & CONTROL and not state & ((SHORTCUT & ~CONTROL) | SHIFT):
            return self.set_mode("en" if self.mode == "zh" else "zh")
        if state & SHORTCUT:
            if self.composition:
                self.reset()
            return False
        if self.mode == "en":
            return False
        if ord('a') <= keyval <= ord('z') or (keyval == ord("'") and self.composition):
            if len(self.composition) < MAX_COMPOSITION:
                self.composition = self.composition[:self.cursor] + chr(keyval) + self.composition[self.cursor:]
                self.cursor += 1
                self.convert()
            return True
        if not self.composition:
            return False
        if keyval == ESCAPE:
            self.reset()
            return True
        if keyval == BACKSPACE:
            if self.cursor:
                self.composition = self.composition[:self.cursor-1] + self.composition[self.cursor:]
                self.cursor -= 1
            self.convert()
            return True
        if keyval == DELETE:
            self.composition = self.composition[:self.cursor] + self.composition[self.cursor+1:]
            self.convert()
            return True
        if keyval in {LEFT, RIGHT, HOME, END}:
            self.cursor = (0 if keyval == HOME else len(self.composition) if keyval == END
                           else max(0, min(len(self.composition), self.cursor + (1 if keyval == RIGHT else -1))))
            self.convert()
            return True
        if keyval in {PAGE_UP, PAGE_DOWN, UP, DOWN}:
            self.move(1 if keyval in {PAGE_DOWN, DOWN} else -1, keyval in {PAGE_UP, PAGE_DOWN})
            return True
        if keyval == 32:
            if self.conversion.candidates:
                self.select(self.conversion.candidates[self.selected].id)
            else:
                self.commit_raw()
            return True
        if ord('1') <= keyval <= ord('9'):
            offset = keyval - ord('1')
            index = self.selected // self.page_size * self.page_size + offset
            if offset < self.page_size and index < len(self.conversion.candidates):
                self.select(self.conversion.candidates[index].id)
                return True
        if keyval in {RETURN, KP_ENTER}:
            self.commit_raw()
            return True
        # Unhandled printable keys and navigation leave no hidden composition.
        # Commit raw text before punctuation; Tab cancels so it can change focus.
        if 0x20 <= keyval <= 0x7E:
            self.commit_raw()
        elif keyval == TAB:
            self.reset()
        return False

    def close(self):
        self.focus_out()
        self.closed = True
        try:
            self.session.close()
        except Exception as exc:
            self.error = self.backend_failed("close", exc)
