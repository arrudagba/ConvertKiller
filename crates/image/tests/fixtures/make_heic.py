"""Regenerates the HEIC fixtures (requires `pip install pillow-heif numpy`).

photo.heic       64x48, 8-bit, with an sRGB ICC profile
alpha.heic       32x32, 8-bit, with an alpha plane (left half transparent)
ten_bit.heic     32x24, 10-bit
rotated.heic     48x64 once displayed: coded 64x48 with a 90-degree `irot`
*.png            the same images as libheif decodes them, for comparison
"""
import numpy as np
import pillow_heif
from PIL import Image, ImageCms

pillow_heif.register_heif_opener()
y, x = np.mgrid[0:48, 0:64]
photo = np.stack([x * 4, y * 5, 128 + 0 * x], axis=-1).astype(np.uint8)
photo[10:20, 10:30] = [255, 0, 0]
icc = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()
Image.fromarray(photo).save("photo.heic", quality=95, icc_profile=icc)

rgba = np.zeros((32, 32, 4), np.uint8)
rgba[..., 1] = 200
rgba[:, 16:, 3] = 255
Image.fromarray(rgba, "RGBA").save("alpha.heic", quality=95)

deep = (np.stack([np.mgrid[0:24, 0:32][1] * 2000, np.full((24, 32), 30000), np.full((24, 32), 50000)], -1)).astype(np.uint16)
pillow_heif.from_bytes(mode="RGB;16", size=(32, 24), data=deep.tobytes()).save("ten_bit.heic", quality=95)

exif = Image.Image().getexif()
exif[0x0112] = 6  # libheif stores the EXIF orientation as an irot transform
Image.fromarray(photo).save("rotated.heic", quality=95, exif=exif.tobytes())

for name in ["photo", "alpha", "rotated"]:
    pillow_heif.open_heif(f"{name}.heic").to_pillow().save(f"{name}.png")
