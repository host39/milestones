"""Builds the Milestones brand kit: logo SVGs and PNGs, app icons, favicon.ico, social images, colour tokens.
python3 milestones-build-kit.py OUT_DIR Outfit.ttf Inter.otf   (needs fonttools, cairosvg, Pillow)"""
import os, sys, json, io, re
import cairosvg
from PIL import Image
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.boundsPen import BoundsPen
OUT, OUTFIT, INTER = sys.argv[1:4]
CLOUD='#F8FAFC'; SLATE='#334155'; HAZE='#CBD5E1'; TANGERINE='#F97316'; WHITE='#FFFFFF'
NIGHT='#0F172A'; TEXT='#1E293B'; MUTED='#64748B'; LINE='#E2E8F0'; ORANGE_T='#C2410C'; ORANGE_D='#FB923C'
def P(*a):
    p=os.path.join(OUT,*a); os.makedirs(os.path.dirname(p),exist_ok=True); return p
def r(v): return f"{v:.2f}".rstrip('0').rstrip('.')
def svg(body,w=512,h=512,title='Milestones'):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {r(w)} {r(h)}" width="{r(w)}" height="{r(h)}" role="img" aria-label="{title}">'
            f'<title>{title}</title>{body}</svg>\n')
def save(text,*path): open(P(*path),'w').write(text); return text
def png(text,path,w,h=None):
    cairosvg.svg2png(bytestring=text.encode(),write_to=path,output_width=round(w),output_height=round(h or w))
def rr(x,y,w,h,rx,fill): return f'<rect x="{r(x)}" y="{r(y)}" width="{r(w)}" height="{r(h)}" rx="{r(rx)}" fill="{fill}"/>'

# ---- the mark: a clipboard with three progress bars. The first part is done, in Tangerine.
PROGRESS=(1,0.7,0.35)
def clipboard(s=1.0, board=WHITE, edge=HAZE, clip=SLATE, track=HAZE, fills=(TANGERINE,SLATE,SLATE), small=False):
    if small:  # favicon drawing: bigger board, thicker bars, two of them
        bx,by,bw,bh,brx,ew=100,104,312,336,44,18; cx,cy,cw,ch,crx=186,72,140,64,22
        bars=[(140,206,232,48),(140,296,232,48)]; prog=(1,0.5)
    else:
        bx,by,bw,bh,brx,ew=140,120,232,280,32,10; cx,cy,cw,ch,crx=206,100,100,44,16
        bars=[(176,196+i*62,160,22) for i in range(3)]; prog=PROGRESS
    g=f'<g transform="translate(256 256) scale({r(s)}) translate(-256 -256)">' if s!=1 else '<g>'
    out=g+rr(bx,by,bw,bh,brx,board)
    if edge: out+=f'<rect x="{bx}" y="{by}" width="{bw}" height="{bh}" rx="{brx}" fill="none" stroke="{edge}" stroke-width="{ew}"/>'
    out+=rr(cx,cy,cw,ch,crx,clip)
    for i,((x,y,w,h),f) in enumerate(zip(bars,prog)):
        if track: out+=rr(x,y,w,h,h/2,track)
        out+=rr(x,y,w*f,h,h/2,fills[i])
    return out+'</g>'
def mono(color,s=1.0):
    """One colour: board outline, clip and the filled part of each bar."""
    g=f'<g transform="translate(256 256) scale({r(s)}) translate(-256 -256)">'
    out=g+f'<rect x="140" y="120" width="232" height="280" rx="32" fill="none" stroke="{color}" stroke-width="20"/>'+rr(206,96,100,48,16,color)
    for i,f in enumerate(PROGRESS): out+=rr(176,196+i*62,160*f,24,12,color)
    return out+'</g>'
def tile(fill=CLOUD,stroke=SLATE): return f'<rect x="4" y="4" width="504" height="504" rx="112" fill="{fill}" stroke="{stroke}" stroke-opacity=".18" stroke-width="8"/>'
def bleed(fill=CLOUD): return f'<rect width="512" height="512" fill="{fill}"/>'

icon      = tile()+clipboard()
icon_dark = tile(SLATE,WHITE)+clipboard(board='#F1F5F9',edge=None,clip='#94A3B8',track=HAZE,fills=(TANGERINE,SLATE,SLATE))
fav       = tile()+clipboard(small=True,fills=(TANGERINE,SLATE))
L=('logo','svg'); LP=('logo','png')
# The main logo is the clipboard on its own. The square versions are for places that only take a square picture.
BOX=(92,88.5,328); SMALLBOX=(64,68.5,384)  # tight square frame around the clipboard and its small drawing
ON_DARK=dict(board='#F1F5F9',edge=None,clip='#94A3B8')
def framed(body,box=BOX):
    x,y,n=box
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{r(x)} {r(y)} {r(n)} {r(n)}" width="{n}" height="{n}" role="img" aria-label="Milestones">'
            f'<title>Milestones</title>{body}</svg>\n')
bare=framed(clipboard()); bare_dark=framed(clipboard(**ON_DARK))
small=framed(clipboard(small=True,fills=(TANGERINE,SLATE)),SMALLBOX)
# the favicon follows the browser's light or dark theme
fav_adaptive=framed('<style>.d{display:none}@media (prefers-color-scheme:dark){.l{display:none}.d{display:inline}}</style>'
    +'<g class="l">'+clipboard(small=True,fills=(TANGERINE,SLATE))+'</g>'
    +'<g class="d">'+clipboard(small=True,fills=(TANGERINE,SLATE),**ON_DARK)+'</g>',SMALLBOX)
save(bare,*L,'milestones-icon.svg')
save(bare_dark,*L,'milestones-icon-on-dark.svg')
save(svg(icon),*L,'milestones-icon-square.svg')
save(svg(icon_dark),*L,'milestones-icon-square-dark.svg')
save(svg(mono(SLATE,1.15)),*L,'milestones-monochrome.svg')
save(svg(mono(WHITE,1.15)),*L,'milestones-monochrome-white.svg')

# ---- wordmark and lockups: "milestones" in Outfit SemiBold, outlined
outfit=instancer.instantiateVariableFont(TTFont(OUTFIT),{"wght":600})
inter=TTFont(INTER)
def text_path(font,s,size,tracking=0):
    gs=font.getGlyphSet(); cmap=font.getBestCmap(); upm=font['head'].unitsPerEm; sc=size/upm
    pen=SVGPathPen(gs); bp=BoundsPen(gs); cx=0
    for ch in s:
        g=cmap[ord(ch)]
        gs[g].draw(TransformPen(pen,(sc,0,0,-sc,cx*sc,0))); gs[g].draw(TransformPen(bp,(sc,0,0,-sc,cx*sc,0)))
        cx+=gs[g].width+tracking
    return pen.getCommands(), bp.bounds
d,(x0,y0,x1,y1)=text_path(outfit,'milestones',112,tracking=-8)
WW=x1-x0; asc=-y0; desc=y1
def wordmark(color):
    pad=4
    return svg(f'<path transform="translate({r(pad-x0)} {r(asc+pad)})" d="{d}" fill="{color}"/>',WW+2*pad,asc+desc+2*pad)
def lockup(ic_body,color):
    ic=144; gap=40; bx,by,bn=BOX; sc=ic/bn; ty=ic/2+asc/2
    b=f'<g transform="scale({sc:.5f}) translate({r(-bx)} {r(-by)})">{ic_body}</g><path transform="translate({r(ic+gap-x0)} {r(ty)})" d="{d}" fill="{color}"/>'
    return svg(b,ic+gap+WW+4,ic)
save(wordmark(SLATE),*L,'milestones-wordmark.svg')
save(wordmark(CLOUD),*L,'milestones-wordmark-light.svg')
save(lockup(clipboard(),SLATE),*L,'milestones-lockup.svg')
save(lockup(clipboard(**ON_DARK),CLOUD),*L,'milestones-lockup-light.svg')

for f in sorted(os.listdir(os.path.join(OUT,*L))):
    t=open(os.path.join(OUT,*L,f)).read()
    w,h=[float(v) for v in re.search(r'viewBox="[\d.]+ [\d.]+ ([\d.]+) ([\d.]+)"',t).groups()]
    if abs(w-h)<1: png(t,P(*LP,f.replace('.svg','.png')),1024)
    else: png(t,P(*LP,f.replace('.svg','.png')),w*4,h*4)

# ---- app icons
I='icons'
save(fav_adaptive,I,'favicon.svg')
for s in (16,32,48,64,128,256,512,1024):
    png(small if s<=48 else bare,P(I,f'icon-{s}.png'),s)
    png(svg(fav if s<=48 else icon),P(I,f'icon-square-{s}.png'),s)
ims=[Image.open(io.BytesIO(cairosvg.svg2png(bytestring=small.encode(),output_width=s,output_height=s))).convert('RGBA') for s in (16,32,48)]
ims[2].save(P(I,'favicon.ico'),format='ICO',sizes=[(16,16),(32,32),(48,48)],append_images=ims[:2])
apple=save(svg(bleed()+clipboard(s=1.12)),I,'apple-touch-icon.svg'); png(apple,P(I,'apple-touch-icon-180.png'),180)
for s in (192,512): png(svg(icon),P(I,f'android-chrome-{s}.png'),s)
mask=save(svg(bleed()+clipboard(s=0.98)),I,'maskable.svg')
for s in (192,512): png(mask,P(I,f'maskable-{s}.png'),s)
monoic=save(svg(mono(WHITE,0.95)),I,'monochrome.svg'); png(monoic,P(I,'monochrome-432.png'),432)

# ---- social
S='social'
av=save(svg(bleed()+clipboard(s=1.2)),S,'github-avatar-500.svg'); png(av,P(S,'github-avatar-500.png'),500)
def line(font,s,size,x,y,fill,tracking=0):
    dd,_=text_path(font,s,size,tracking); return f'<path transform="translate({x} {y})" d="{dd}" fill="{fill}"/>'
dots=''.join(f'<circle cx="{x}" cy="{y}" r="1.4" fill="{LINE}"/>' for x in range(14,1280,28) for y in range(14,640,28))
ban=f'<rect width="1280" height="640" fill="{CLOUD}"/>{dots}'
ban+=f'<g transform="translate(116 290)"><path transform="translate({r(-x0*1.12)} 0) scale(1.12)" d="{d}" fill="{SLATE}"/></g>'
ban+=line(inter,'Management for long-term projects.',30,118,372,MUTED)
ban+=f'<circle cx="124" cy="470" r="6" fill="{TANGERINE}"/>'+line(inter,'github.com/host39/milestones',22,140,478,MUTED)
ban+=f'<g transform="translate(852 176) scale({288/BOX[2]:.5f}) translate({r(-BOX[0])} {r(-BOX[1])})">{clipboard()}</g>'
ban=save(svg(ban,1280,640),S,'banner-1280x640.svg'); png(ban,P(S,'banner-1280x640.png'),1280,640)

# ---- colours
C='colors'
tokens={"color":{
 "accent":{"light":ORANGE_T,"dark":ORANGE_D,"usage":"Buttons, links, selection (5.2:1 on white, 7.9:1 on Night)"},
 "accent-hover":{"light":"#9A3412","dark":"#FDBA74","usage":"Hover and pressed"},
 "on-accent":{"light":WHITE,"dark":NIGHT,"usage":"Text and icons on an accent fill"},
 "canvas":{"light":CLOUD,"dark":NIGHT,"usage":"Page background"},
 "surface":{"light":WHITE,"dark":TEXT,"usage":"Cards, dialogs"},
 "line":{"light":LINE,"dark":SLATE,"usage":"Borders, dividers"},
 "fg":{"light":TEXT,"dark":"#F1F5F9","usage":"Body text"},
 "muted":{"light":MUTED,"dark":"#94A3B8","usage":"Secondary text"},
 "progress-track":{"light":HAZE,"dark":"#475569","usage":"Empty part of a progress bar"},
 "progress":{"light":SLATE,"dark":"#94A3B8","usage":"Filled part of a progress bar"},
 "done":{"light":TANGERINE,"dark":ORANGE_D,"usage":"Finished part or milestone reached (artwork, never text)"},
 "at-risk":{"light":"#B91C1C","dark":"#F87171","usage":"Late or at risk (6.5:1 / 6.5:1)"},
 "brand":{"cloud":CLOUD,"slate":SLATE,"haze":HAZE,"tangerine":TANGERINE,"usage":"Logo and artwork only"}},
 "font":{"heading":"Outfit","body":"Inter"}}
json.dump(tokens,open(P(C,'tokens.json'),'w'),indent=2)
css=['/* Milestones colour tokens for the app.',
     '   Text tokens are 4.5:1 or more (WCAG AA) on canvas and surface in their theme. */',':root {','  color-scheme: light dark;']
for k,v in tokens['color'].items():
    if k=='brand':
        for n,c in v.items():
            if n!='usage': css.append(f'  --ms-brand-{n}: {c}; /* logo and artwork only */')
    else: css.append(f'  --ms-{k}: light-dark({v["light"]}, {v["dark"]}); /* {v["usage"]} */')
css+=['  --ms-font-heading: "Outfit", "Inter", system-ui, sans-serif;','  --ms-font-body: "Inter", system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;','}',
      ':root[data-theme="light"] { color-scheme: light; }',':root[data-theme="dark"]  { color-scheme: dark; }']
open(P(C,'tokens.css'),'w').write('\n'.join(css)+'\n')
sw=[('Cloud',CLOUD),('Slate',SLATE),('Haze',HAZE),('Tangerine',TANGERINE),('Orange text',ORANGE_T),('Orange on dark',ORANGE_D),('Night',NIGHT)]
pb=f'<rect width="1120" height="300" fill="#FFFFFF"/>'
for i,(n,c) in enumerate(sw):
    x=24+i*156; pb+=f'<rect x="{x}" y="24" width="140" height="180" rx="18" fill="{c}" stroke="{LINE}" stroke-width="2"/>'
    pb+=line(inter,n,20,x+2,240,TEXT)+line(inter,c,18,x+2,270,MUTED)
pal=save(svg(pb,1120,300,'Milestones palette'),C,'palette.svg'); png(pal,P(C,'palette.png'),1120,300)
print('built', OUT)
