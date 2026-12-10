"""Tile contact-sheet stills: each beat as a wide still beside its tall still."""
import sys, glob, os
from PIL import Image, ImageDraw
d = sys.argv[1]
wides = sorted(glob.glob(os.path.join(d, 'wide-*.png')))
cells = []
for w in wides:
    t = w.split('wide-')[1][:-4]
    a = Image.open(w).resize((480, 270)); b = Image.open(w.replace('wide-', 'tall-')).resize((152, 270))
    c = Image.new('RGB', (480 + 152 + 8, 290), (34, 34, 34)); c.paste(a, (0, 0)); c.paste(b, (488, 0))
    ImageDraw.Draw(c).text((4, 274), f'{float(t):g}s', fill=(200, 200, 200)); cells.append(c)
cols = 3; rows = (len(cells) + cols - 1) // cols
sheet = Image.new('RGB', (cols * 648, rows * 298), (20, 20, 20))
for i, c in enumerate(cells): sheet.paste(c, ((i % cols) * 648 + 4, (i // cols) * 298 + 4))
sheet.save(os.path.join(d, 'sheet.png')); print(sheet.size)
