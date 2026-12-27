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


class WeightFormatTests(unittest.TestCase):
    TENSORS = {"model.diffusion_model.out.2.weight": {"dtype": "F16", "shape": [4], "data_offsets": [0, 8]}}

    def test_letters_in_a_thumbnail_say_nothing(self):
        # a picture written as text has every short name in it, sooner or later
        for word in ("mlx", "MLX", "/mflux+", "torchao"):
            with self.subTest(word=word):
                picture = "data:image/jpeg;base64," + "Ab9" * 200 + word + "Zq7" * 200
                hdr = {"__metadata__": {"modelspec.title": "A model", "modelspec.thumbnail": picture}, **self.TENSORS}
                self.assertIsNone(MODULE._st_problem(hdr))

    def test_files_for_a_mac_are_still_told_apart(self):
        for meta in ({"mflux_version": "0.24.0"}, {"format": "mlx"}, {"converted_with": "mlx-lm 0.2"}):
            with self.subTest(meta=meta):
                self.assertIn("MLX", MODULE._st_problem({"__metadata__": meta, **self.TENSORS}))
        self.assertIn("MLX", MODULE._st_problem({"a.scales": {}, "a.biases": {}}))
        self.assertIn("torchao", MODULE._st_problem({"__metadata__": {"quantization": "{\"_type\": \"torchao\"}"}, **self.TENSORS}))


if __name__ == "__main__":
    unittest.main()
