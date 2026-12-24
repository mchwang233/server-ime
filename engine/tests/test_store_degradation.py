#!/usr/bin/env python3
"""A personal store that cannot be read must not stop conversion (real libpinyin)."""
import json
from pathlib import Path
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'src'))
from server_ime_engine import core
from server_ime_engine.platform_adapter import PlatformSession
from server_ime_engine import lexicon_adapter as lx


class StoreDegradationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name) / 'learning'
        retry, core.STORE_RETRY = core.STORE_RETRY, 0.05
        self.addCleanup(setattr, core, 'STORE_RETRY', retry)

    def session(self):
        session = PlatformSession(config={'learning': True}, user_data_dir=self.path)
        self.addCleanup(session.close)
        return session

    def test_stale_meta_is_healed_while_typing(self):
        session = self.session()
        store = session._engine._store
        store.record_commit('你好', "ni'hao")
        meta = json.loads(store.meta_path.read_text())
        rows = [json.loads(line) for line in store.words_path.read_text().splitlines()]
        rows[0]['count'] = 7  # words.jsonl newer than meta.json
        store.words_path.write_text(''.join(json.dumps(r, ensure_ascii=False) + '\n' for r in rows))
        store.meta_path.write_text(json.dumps(meta))  # new mtime, stale hash
        with self.assertLogs('server_ime.engine', 'WARNING') as logs:
            self.assertTrue(session.convert('nihao', 5).candidates)
        self.assertIn('store_healed', logs.output[0])
        self.assertTrue(lx.UserStore(self.path).verify()['ok'])
        self.assertTrue(self.session().convert('nihao', 5).candidates)

    def test_unreadable_store_degrades_and_recovers(self):
        session = self.session()
        words = session._engine._store.words_path
        words.write_text('not json\n')
        with self.assertLogs('server_ime.engine', 'WARNING') as logs:
            self.assertTrue(session.convert('nihao', 5).candidates)
            restarted = self.session()  # a new process / login still types
            self.assertTrue(restarted.convert('nihao', 5).candidates)
        self.assertTrue(any('store_unavailable code=store_corrupt' in line for line in logs.output))
        for line in logs.output:
            self.assertNotIn('nihao', line)
        self.assertEqual(restarted._engine.learning_status()['store_error'], 'store_corrupt')
        words.write_text('')
        time.sleep(0.1)
        with self.assertLogs('server_ime.engine', 'WARNING') as logs:
            self.assertTrue(restarted.convert('nihao', 5).candidates)
        self.assertTrue(any('store_recovered' in line for line in logs.output))
        self.assertIsNone(restarted._engine.learning_status()['store_error'])


if __name__ == '__main__':
    unittest.main()
