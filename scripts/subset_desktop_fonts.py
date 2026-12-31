"""Build the desktop label fonts from Noto Sans CJK Sans2.004.

Run it with every list of words the app draws:

    subset_desktop_fonts.py <folder with the four OTFs> src/desktop_locale/catalog.rs \\
        src/desktop_locale/fonts --also src/windows/model_intelligence/words.rs
"""

import argparse
from hashlib import file_digest
import json
from pathlib import Path
import re

from fontTools import subset
from fontTools.ttLib import TTFont


FONTS = {
    'tc': (1, '年月日一二三四五六七八九十', 'dce08bd4fd91aa8aa76ed8fea4b694c2dfb8550f67871e326843212ddbeb88b4'),
    'sc': (2, '年月日一二三四五六七八九十', '2c76254f6fc379fddfce0a7e84fb5385bb135d3e399294f6eeb6680d0365b74b'),
    'kr': (3, '년월일', '6bcb2a0703aa137e874fc2dffa85f6c21ba9a67fa329e81b8c801663af7e992a'),
    'jp': (4, '年月日', '68a3fc98800b2a27b371f2fb79991daf3633bd89309d4ffaa6946fd587f375b5'),
}
ROW = re.compile(r'(?m)(?:=>|^)\s*(\[(?:\s*"(?:[^"\\]|\\.)*"\s*,?)+\])')


def translations(catalog):
    rows = []
    for match in ROW.finditer(catalog.read_text(encoding='utf-8')):
        row = json.loads(re.sub(r',\s*\]$', ']', match[1]))
        if len(row) != 7:
            raise ValueError('Expected seven desktop languages in each row')
        rows.append(row)
    if not rows:
        raise ValueError('No desktop translations found')
    return rows


def font_subset(source, output, tag, chars, expected):
    with source.open('rb') as raw:
        if file_digest(raw, 'sha256').hexdigest() != expected:
            raise ValueError(f'Unexpected source font {source.name}')
    with TTFont(source, recalcTimestamp=False) as font:
        options = subset.Options()
        options.name_IDs = [0, 1, 2, 3, 4, 6, 13, 14, 16, 17]
        worker = subset.Subsetter(options=options)
        worker.populate(unicodes=chars)
        worker.subset(font)
        family = 'Token Monitor Locale ' + tag.upper()
        postscript = 'TokenMonitorLocale' + tag.upper() + '-Regular'
        names = {1: family, 2: 'Regular', 3: postscript, 4: family, 6: postscript}
        font['name'].names = [name for name in font['name'].names
                              if name.nameID not in (*names, 16, 17)]
        for name_id, value in names.items():
            font['name'].setName(value, name_id, 3, 1, 0x409)
        cff = font['CFF '].cff
        cff.fontNames[0] = postscript
        cff.topDictIndex[0].FamilyName = family
        cff.topDictIndex[0].FullName = family
        missing = chars.difference(font.getBestCmap())
        if missing:
            raise ValueError(f'Missing glyphs in {tag}: ' + ''.join(map(chr, sorted(missing))))
        font.save(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('catalog', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--also', type=Path, action='append', default=[],
                        help='another file with rows of the same seven languages')
    args = parser.parse_args()
    rows = [row for source in (args.catalog, *args.also) for row in translations(source)]
    args.output.mkdir(parents=True, exist_ok=True)
    for tag, (column, dates, expected) in FONTS.items():
        chars = {ord(ch) for ch in dates + ''.join(row[column] for row in rows) if ord(ch) >= 0x2E80}
        path = args.output / (tag + '.otf')
        font_subset(args.source / f'NotoSansCJK{tag}-Regular.otf', path, tag, chars, expected)
        print(f'{path.name} {len(chars)} characters, {path.stat().st_size} bytes')


if __name__ == '__main__':
    main()
