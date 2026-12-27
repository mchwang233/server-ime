"""Versioned candidate/status interface on the SAME private IBus connection."""
import json
from gi.repository import Gio, GLib
from .port import DisplayConversion

BUS_NAME = "org.freedesktop.IBus.ServerIME"
OBJECT_PATH = "/org/freedesktop/IBus/ServerIME/State"
INTERFACE = "org.superpartner.ServerIME1"
XML = """<node><interface name="org.superpartner.ServerIME1">
<method name="ListContexts"><arg name="contexts" type="as" direction="out"/></method>
<method name="GetState"><arg name="context" type="s" direction="in"/><arg name="json" type="s" direction="out"/></method>
<method name="SelectCandidate"><arg name="context" type="s" direction="in"/><arg name="id" type="s" direction="in"/><arg name="revision" type="t" direction="in"/><arg name="accepted" type="b" direction="out"/></method>
<method name="Page"><arg name="context" type="s" direction="in"/><arg name="delta" type="i" direction="in"/><arg name="revision" type="t" direction="in"/><arg name="accepted" type="b" direction="out"/></method>
<method name="SetMode"><arg name="context" type="s" direction="in"/><arg name="mode" type="s" direction="in"/><arg name="revision" type="t" direction="in"/><arg name="accepted" type="b" direction="out"/></method>
<signal name="StateChanged"><arg name="context" type="s"/><arg name="json" type="s"/></signal>
<signal name="ContextRemoved"><arg name="context" type="s"/></signal>
</interface></node>"""

# Use the same compact encoding for metadata and the full candidate array.
_encode_state = json.JSONEncoder(ensure_ascii=False, separators=(",", ":")).encode


class StateService:
    def __init__(self, connection):
        self.connection = connection
        self.controllers = {}
        self._active_rows = None
        info = Gio.DBusNodeInfo.new_for_xml(XML)
        self.registration = connection.register_object(OBJECT_PATH, info.interfaces[0], self.call, None, None)

    def add(self, controller):
        self.controllers[controller.context_id] = controller

    def _encode(self, state):
        # Only the active, visible list is reusable. Never retain an input
        # history, a preedit, or a whole snapshot with a previous revision.
        rows = state["candidates"]
        if (not rows or not state["candidate_visible"] or state["private"] or state["direct_input"]
                or not state["focused"] or not state["enabled"] or state["mode"] != "zh"):
            self._active_rows = None
            return _encode_state(state)
        if type(rows) is DisplayConversion:
            # Immutable and owned by the active conversion. Do not retain
            # another copy across revisions, losing focus or entering a PIN.
            self._active_rows = None
            return self._with_rows(state, rows.rows_json)
        context = state["context_id"]
        cached = self._active_rows
        if cached is not None and context == cached[0] and rows == cached[1]:
            encoded = cached[2]
        else:
            # Snapshot rows are independent mutable dicts with scalar fields.
            # Copy before comparing on the next move, including annotations.
            encoded = _encode_state(rows)
            self._active_rows = context, [row.copy() for row in rows], encoded
        return self._with_rows(state, encoded)

    @staticmethod
    def _with_rows(state, encoded):
        meta = state.copy()
        del meta["candidates"]
        # Both fragments are encoded JSON. Never interpolate raw text.
        return _encode_state(meta)[:-1] + ',"candidates":' + encoded + '}'

    def publish(self, state):
        if self.connection.is_closed():
            self._active_rows = None
            return
        body = GLib.Variant.new_tuple(GLib.Variant.new_string(state["context_id"]),
                                      GLib.Variant.new_string(self._encode(state)))
        self.connection.emit_signal(None, OBJECT_PATH, INTERFACE, "StateChanged",
                                    body)

    def remove(self, context_id):
        if self._active_rows is not None and self._active_rows[0] == context_id:
            self._active_rows = None
        self.controllers.pop(context_id, None)
        if self.connection.is_closed():
            return
        self.connection.emit_signal(None, OBJECT_PATH, INTERFACE, "ContextRemoved",
                                    GLib.Variant("(s)", (context_id,)))

    def call(self, connection, sender, path, interface, method, parameters, invocation):
        args = parameters.unpack()
        if method == "ListContexts":
            invocation.return_value(GLib.Variant("(as)", (sorted(self.controllers),)))
            return
        controller = self.controllers.get(args[0])
        if controller is None:
            invocation.return_dbus_error(INTERFACE + ".UnknownContext", "The input context no longer exists")
            return
        if method == "GetState":
            invocation.return_value(GLib.Variant("(s)", (self._encode(controller.publication()),)))
            return
        if method == "SelectCandidate":
            accepted = controller.select(args[1], args[2])
        elif method == "Page":
            accepted = args[1] in {-1, 1} and controller.move(args[1], page=True, revision=args[2])
        elif method == "SetMode":
            accepted = controller.set_mode(args[1], args[2])
        else:
            invocation.return_dbus_error(INTERFACE + ".UnknownMethod", "Unknown method")
            return
        invocation.return_value(GLib.Variant("(b)", (accepted,)))

    def close(self):
        self._active_rows = None
        self.connection.unregister_object(self.registration)
