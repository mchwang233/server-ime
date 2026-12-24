"""Operational event log lines; employee_id=platform.

Lines look like ``server-ime-event <time> <logger> <event> key=value ...`` and go
to the service's stderr (the supervisor keeps it in run/service.log).  Values
are reduced to [A-Za-z0-9_.-] so no key, input, candidate or entry text can be
written; ime-diagnose reads only lines of this shape.
"""
import logging
import re

PREFIX = "server-ime-event"
LOG = logging.getLogger("server_ime.platform")


def _token(value):
    return re.sub(r"[^A-Za-z0-9_.-]", "", str(value))[:48] or "-"


def log_event(event, logger=LOG, **fields):
    logger.warning(" ".join([event] + [f"{key}={_token(value)}" for key, value in fields.items()]))


def configure():
    """Send server_ime.* events to stderr once per process."""
    root = logging.getLogger("server_ime")
    if any(getattr(h, "_server_ime", False) for h in root.handlers):
        return
    handler = logging.StreamHandler()
    handler._server_ime = True
    handler.setFormatter(logging.Formatter(PREFIX + " %(asctime)s %(name)s %(message)s",
                                           "%Y-%m-%dT%H:%M:%S%z"))
    root.addHandler(handler)
    root.setLevel(logging.WARNING)
    root.propagate = False
