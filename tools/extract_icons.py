# -*- coding: utf-8 -*-
"""
从 PE 可执行文件中提取图标资源（RT_ICON / RT_GROUP_ICON）。
纯标准库实现 PE 资源目录解析，无需 pefile。
用法: python extract_icons.py <exe路径> <输出目录>
"""
import os
import struct
import sys

RT_ICON = 3
RT_GROUP_ICON = 14


class PE:
    def __init__(self, path):
        with open(path, "rb") as f:
            self.data = f.read()
        d = self.data
        if d[:2] != b"MZ":
            raise ValueError("不是有效的 PE 文件 (缺少 MZ)")
        pe_off = struct.unpack_from("<I", d, 0x3C)[0]
        if d[pe_off:pe_off + 4] != b"PE\0\0":
            raise ValueError("不是有效的 PE 文件 (缺少 PE 头)")
        coff = pe_off + 4
        self.num_sections = struct.unpack_from("<H", d, coff + 2)[0]
        self.opt_hdr_size = struct.unpack_from("<H", d, coff + 16)[0]
        opt = coff + 20
        self.magic = struct.unpack_from("<H", d, opt)[0]
        self.pe32_plus = self.magic == 0x20B
        # 数据目录起点
        if self.pe32_plus:
            dd_start = opt + 112
        else:
            dd_start = opt + 96
        self.num_dd = struct.unpack_from("<I", d, dd_start - 4)[0]
        self.dd = []
        for i in range(min(self.num_dd, 16)):
            rva, size = struct.unpack_from("<II", d, dd_start + i * 8)
            self.dd.append((rva, size))
        # 节表
        sec_start = opt + self.opt_hdr_size
        self.sections = []
        for i in range(self.num_sections):
            off = sec_start + i * 40
            name = d[off:off + 8].rstrip(b"\0").decode("latin-1")
            vsize, vaddr, rawsize, rawptr = struct.unpack_from("<IIII", d, off + 8)
            self.sections.append((name, vaddr, vsize, rawptr, rawsize))
        self.res_rva, self.res_size = self.dd[2] if len(self.dd) > 2 else (0, 0)

    def rva_to_offset(self, rva):
        for name, vaddr, vsize, rawptr, rawsize in self.sections:
            if vaddr <= rva < vaddr + max(vsize, rawsize):
                return rawptr + (rva - vaddr)
        return None

    def read_rva(self, rva, size):
        off = self.rva_to_offset(rva)
        if off is None:
            return None
        return self.data[off:off + size]


def parse_resource_dir(pe, base_off, dir_off, depth=0, path=()):
    """返回 { (type_id_or_name, name_id): [数据块列表] }"""
    d = pe.data
    named = struct.unpack_from("<H", d, dir_off + 12)[0]
    ids = struct.unpack_from("<H", d, dir_off + 14)[0]
    total = named + ids
    out = {}
    for i in range(total):
        e = dir_off + 16 + i * 8
        name_field = struct.unpack_from("<I", d, e)[0]
        offset_field = struct.unpack_from("<I", d, e + 4)[0]
        if name_field & 0x80000000:
            str_off = base_off + (name_field & 0x7FFFFFFF)
            slen = struct.unpack_from("<H", d, str_off)[0]
            key = d[str_off + 2:str_off + 2 + slen * 2].decode("utf-16-le")
        else:
            key = name_field
        if offset_field & 0x80000000:
            sub = base_off + (offset_field & 0x7FFFFFFF)
            out[key] = parse_resource_dir(pe, base_off, sub, depth + 1, path + (key,))
        else:
            de = base_off + offset_field
            rva, size, cp, res = struct.unpack_from("<IIII", d, de)
            out[key] = [(rva, size)]
    return out


def flatten_leaves(node):
    """资源树第三层是语言 ID，叶子为 [(rva, size)]。把语言层压平。"""
    if isinstance(node, list):
        return node
    if isinstance(node, dict):
        out = []
        for v in node.values():
            out.extend(flatten_leaves(v))
        return out
    return []


def collect_icons(pe):
    """返回 (groups: {name: [item,...]}, icons: {id: blob})"""
    if not pe.res_rva:
        return {}, {}
    base = pe.rva_to_offset(pe.res_rva)
    tree = parse_resource_dir(pe, base, base, 0, ())

    icons = {}
    if RT_ICON in tree:
        for iid, node in tree[RT_ICON].items():
            for rva, size in flatten_leaves(node):
                blob = pe.read_rva(rva, size)
                if blob:
                    icons.setdefault(iid, blob)

    groups = {}
    if RT_GROUP_ICON in tree:
        for gname, node in tree[RT_GROUP_ICON].items():
            for rva, size in flatten_leaves(node):
                blob = pe.read_rva(rva, size)
                if not blob or len(blob) < 6:
                    continue
                count = struct.unpack_from("<H", blob, 4)[0]
                items = []
                for k in range(count):
                    off = 6 + k * 14
                    if off + 14 > len(blob):
                        break
                    (bw, bh, bcc, bres, planes, bits,
                     nbytes, nid) = struct.unpack_from("<BBBBHHIH", blob, off)
                    items.append({
                        "w": bw, "h": bh, "colors": bcc, "planes": planes,
                        "bits": bits, "bytes": nbytes, "id": nid,
                    })
                if items:
                    groups.setdefault(gname, items)
    return groups, icons


def build_ico(items, icons):
    """把 group items + icon blobs 组装成 .ico 字节"""
    count = len(items)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + count * 16
    dir_entries = b""
    data = b""
    for it in items:
        blob = icons.get(it["id"])
        if blob is None:
            continue
        dir_entries += struct.pack("<BBBBHHII",
                                   it["w"], it["h"], it["colors"], 0,
                                   it["planes"], it["bits"], len(blob), offset)
        data += blob
        offset += len(blob)
    return header + dir_entries + data


def main():
    exe = sys.argv[1]
    outdir = sys.argv[2]
    os.makedirs(outdir, exist_ok=True)

    pe = PE(exe)
    groups, icons = collect_icons(pe)
    print("文件: %s" % exe)
    print("资源段 RVA=0x%X size=%d" % (pe.res_rva, pe.res_size))
    print("找到 RT_ICON: %d 个, RT_GROUP_ICON: %d 组\n" % (len(icons), len(groups)))

    written = []
    for gname, items in sorted(groups.items(), key=lambda kv: kv[0]):
        sizes = sorted({(it["w"] or 256, it["h"] or 256) for it in items})
        print("组 ID %-6s 包含 %d 个图像, 尺寸: %s" %
              (gname, len(items), ", ".join("%dx%d" % s for s in sizes)))
        ico_blob = build_ico(items, icons)
        base = "icon_group_%s.ico" % gname
        p = os.path.join(outdir, base)
        with open(p, "wb") as f:
            f.write(ico_blob)
        written.append(p)

    # 用 Pillow 把每个 ico 拆成 PNG
    from PIL import Image
    pngs = []
    for p in written:
        try:
            im = Image.open(p)
            available = sorted(im.ico.sizes(), key=lambda s: s[0] * s[1])
            print("\n%s -> 可用尺寸: %s" % (os.path.basename(p),
                                          ", ".join("%dx%d" % s for s in available)))
            for s in available:
                img = im.ico.getimage(s)
                out = os.path.join(outdir, "%s_%dx%d.png" %
                                   (os.path.basename(p)[:-4], s[0], s[1]))
                img.save(out)
                pngs.append(out)
                print("   导出 %s  mode=%s  %s" %
                      (os.path.basename(out), img.mode, img.size))
        except Exception as e:
            print("PNG 导出失败 %s: %s" % (p, e))
    print("\n输出目录: %s" % outdir)


if __name__ == "__main__":
    main()
