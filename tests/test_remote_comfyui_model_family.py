import importlib.util
import os
import sys
import unittest
from pathlib import Path


sys.dont_write_bytecode = True
os.environ.setdefault("COLAB_API_KEY", "test-key-for-unit-tests-only-000000")
SCRIPT_PATH = Path(__file__).resolve().parents[1] / "src-tauri/scripts/remote_comfyui.py"
SPEC = importlib.util.spec_from_file_location("remote_comfyui_under_test", SCRIPT_PATH)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class ModelFamilySelectionTests(unittest.TestCase):
    FAMILIES = ("checkpoint", "custom_media")

    def test_colab_app_model_key_selects_every_supported_family(self):
        for family in self.FAMILIES:
            with self.subTest(family=family):
                self.assertEqual(MODULE._resolve_model_family({"COLAB_IMAGE_MODEL": family}), family)

    def test_legacy_image_model_key_remains_supported(self):
        self.assertEqual(MODULE._resolve_model_family({"IMAGE_MODEL": "checkpoint"}), "checkpoint")

    def test_colab_app_key_takes_precedence(self):
        env = {"COLAB_IMAGE_MODEL": "checkpoint", "IMAGE_MODEL": "custom_media"}
        self.assertEqual(MODULE._resolve_model_family(env), "checkpoint")

    def test_normalizes_case_and_whitespace(self):
        self.assertEqual(MODULE._resolve_model_family({"COLAB_IMAGE_MODEL": "  CHECKPOINT  "}), "checkpoint")

    def test_missing_or_invalid_key_falls_back_to_universal_pipeline(self):
        self.assertEqual(MODULE._resolve_model_family({}), "custom_media")
        self.assertEqual(MODULE._resolve_model_family({"COLAB_IMAGE_MODEL": "unknown"}), "custom_media")


if __name__ == "__main__":
    unittest.main()
