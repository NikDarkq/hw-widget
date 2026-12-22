# Рисует значок программы (белый градусник на синей плитке) и картинки установщика.
# Запуск: python tools/icon.py (нужен Pillow).
from PIL import Image, ImageDraw

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
TOP, BOTTOM = (76, 194, 255), (0, 95, 184)
WHITE, HOT = (255, 255, 255, 255), (255, 92, 77, 255)
SCALE = 16  # рисуем крупно, потом уменьшаем


def gradient(width, height):
    line = Image.new('RGBA', (1, height))
    for y in range(height):
        k = y / height
        line.putpixel((0, y), tuple(round(a + (b - a) * k) for a, b in zip(TOP, BOTTOM)) + (255,))
    return line.resize((width, height))


def thermometer(d, s, wall, left=0, top=0):
    def capsule(up, down, r, bulb_r, color):
        x, y = left + s * 0.5, top + s * 0.69
        d.rounded_rectangle((x - s * r, top + s * up, x + s * r, top + s * down), radius=s * r, fill=color)
        d.ellipse((x - s * bulb_r, y - s * bulb_r, x + s * bulb_r, y + s * bulb_r), fill=color)

    capsule(0.14, 0.72, 0.125, 0.185, WHITE)
    capsule(0.36, 0.72, 0.125 - wall, 0.185 - wall, HOT)


def icon(size):
    s = size * SCALE
    mask = Image.new('L', (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, s - 1, s - 1), radius=s * 0.22, fill=255)
    image = Image.new('RGBA', (s, s), (0, 0, 0, 0))
    image.paste(gradient(s, s), (0, 0), mask)
    # На мелких значках стенки толще: иначе градусник расплывается.
    thermometer(ImageDraw.Draw(image), s, 0.055 if size >= 32 else 0.07)
    return image.resize((size, size), Image.LANCZOS)


def banner(width, height):
    """Высокая картинка первой и последней страниц установщика."""
    w, h, s = width * 4, height * 4, width * 4
    image = gradient(w, h)
    thermometer(ImageDraw.Draw(image), s, 0.055, 0, (h - s) // 2)
    return image.resize((width, height), Image.LANCZOS)


if __name__ == '__main__':
    images = [icon(s) for s in SIZES]
    images[-1].save('assets/hw-widget.ico', format='ICO', sizes=[(s, s) for s in SIZES], append_images=images[:-1])
    icon(159).save('installer/wizard-small.png')
    banner(430, 824).save('installer/wizard.png')
