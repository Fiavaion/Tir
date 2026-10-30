# Starter material textures

Three texture sets from [Poly Haven](https://polyhaven.com), released under
[CC0 1.0 Universal](https://polyhaven.com/license) (public domain; no attribution required,
we credit them anyway). The licence was checked on each asset page on 30 October 2026.

| Tír file | Poly Haven asset | Source file | Author |
|---|---|---|---|
| `grass_albedo.jpg` | [Leafy Grass](https://polyhaven.com/a/leafy_grass) | `leafy_grass_diff_1k.jpg` | Charlotte Baglioni |
| `grass_normal.png` | [Leafy Grass](https://polyhaven.com/a/leafy_grass) | `leafy_grass_nor_dx_1k.png` | Charlotte Baglioni |
| `grass_rough.jpg` | [Leafy Grass](https://polyhaven.com/a/leafy_grass) | `leafy_grass_rough_1k.jpg` | Charlotte Baglioni |
| `rock_albedo.jpg` | [Rock 01](https://polyhaven.com/a/rock_01) | `rock_01_diff_1k.jpg` | Rob Tuytel |
| `rock_normal.png` | [Rock 01](https://polyhaven.com/a/rock_01) | `rock_01_nor_dx_1k.png` | Rob Tuytel |
| `rock_rough.jpg` | [Rock 01](https://polyhaven.com/a/rock_01) | `rock_01_rough_1k.jpg` | Rob Tuytel |
| `snow_albedo.jpg` | [Snow 02](https://polyhaven.com/a/snow_02) | `snow_02_diff_1k.jpg` | Rob Tuytel |
| `snow_normal.png` | [Snow 02](https://polyhaven.com/a/snow_02) | `snow_02_nor_dx_1k.png` | Rob Tuytel |
| `snow_rough.jpg` | [Snow 02](https://polyhaven.com/a/snow_02) | `snow_02_rough_1k.jpg` | Rob Tuytel |

Downloaded from `https://dl.polyhaven.org/file/ph-assets/Textures/<jpg|png>/1k/<asset>/`.

Changes made for Tír:

- Colour and roughness JPGs are unchanged (1024 × 1024).
- Normal maps are Poly Haven's **DirectX** variant (`nor_dx`, green channel pointing down, as
  Unreal expects), downscaled to 512 × 512 with Lanczos filtering, renormalised and saved as
  8-bit RGB PNG, so the whole pack stays under 8 MB.
