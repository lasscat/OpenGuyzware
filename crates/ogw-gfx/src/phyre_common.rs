//! Shared big-endian Sony PhyreEngine `PHYR` (`GCM\0`) container, namespace,
//! compressed fixup stream, and row-major / row-vector 3D math helpers.

use ogw_vfs::maybe_gunzip;

use crate::gim::{GfxError, Result};
use crate::phyre_tex::{PHYR_HEADER_MIN_SIZE, PHYR_MAGIC, PHYR_PLATFORM_GCM};

pub(crate) const INSTANCE_LIST_HEADER_SIZE: usize = 36;
pub(crate) const USER_FIXUP_RECORD_SIZE: usize = 12;
pub(crate) const HEADER_CLASS_CHILD_SIZE: usize = 16;

/// Parsed `PClusterHeaderGCM` (88 bytes, big-endian).
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PhyrHeader {
    pub header_size: usize,
    pub namespace_size: usize,
    pub instance_list_count: usize,
    pub array_fixup_size: usize,
    pub array_fixup_count: usize,
    pub pointer_fixup_size: usize,
    pub pointer_fixup_count: usize,
    pub pointer_array_fixup_size: usize,
    pub pointer_array_fixup_count: usize,
    pub pointers_in_arrays_count: usize,
    pub user_fixup_count: usize,
    pub user_fixup_data_size: usize,
    pub total_data_size: usize,
    pub header_class_instance_count: usize,
    pub header_class_child_count: usize,
    pub vram_buffer_size: usize,
}

/// Reflected member definition from `PPackedNamespace`.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct PhyrMemberDef {
    pub name: String,
    pub type_id: u32,
    pub value_offset: u32,
    pub size_in_bytes: u32,
    pub flags: u32,
    pub array_count: u32,
}

/// Reflected class definition from `PPackedNamespace`.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct PhyrClassDef {
    pub name: String,
    pub base_id: u32,
    pub size: usize,
    pub members: Vec<PhyrMemberDef>,
}

/// Parsed `PInstanceListHeader` together with byte slices into the container buffer.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct PhyrInstanceList {
    pub index: usize,
    pub class_id: u32,
    pub class_name: String,
    pub count: usize,
    pub size: usize,
    pub objects_size: usize,
    pub arrays_size: usize,
    #[allow(dead_code)]
    pub pointers_in_arrays_count: usize,
    pub array_fixup_count: usize,
    pub pointer_fixup_count: usize,
    pub pointer_array_fixup_count: usize,
    pub objects_range: (usize, usize),
    pub arrays_range: (usize, usize),
}

impl PhyrInstanceList {
    #[inline]
    pub fn objects<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.objects_range.0..self.objects_range.1]
    }

    #[inline]
    pub fn arrays<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        &data[self.arrays_range.0..self.arrays_range.1]
    }
}

/// Single `PUserFixup` descriptor (1-based indexed by compressed pointer fixup streams).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct PhyrUserFixup {
    pub kind_or_type_id: u32,
    pub byte_len: u32,
    pub token: String,
    /// When `byte_len == 2`, stores the big-endian `u16` index into `PAssetReferenceImport`
    /// (used by `PParameterBuffer` texture/shader import fixups!).
    pub import_index: Option<u16>,
}

/// Fully sliced big-endian `PHYR` (`GCM\0`) container with raw fixup streams and VRAM tail.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct PhyrContainer {
    pub data: Vec<u8>,
    pub header: PhyrHeader,
    #[allow(dead_code)]
    pub classes: Vec<PhyrClassDef>,
    pub lists: Vec<PhyrInstanceList>,
    pub user_fixups: Vec<PhyrUserFixup>,
    #[allow(dead_code)]
    pub pointer_array_fixups_range: (usize, usize),
    pub pointer_fixups_range: (usize, usize),
    pub array_fixups_range: (usize, usize),
    pub vram_range: (usize, usize),
}

impl PhyrContainer {
    #[inline]
    pub fn vram(&self) -> &[u8] {
        &self.data[self.vram_range.0..self.vram_range.1]
    }

    #[inline]
    pub fn array_fixups(&self) -> &[u8] {
        &self.data[self.array_fixups_range.0..self.array_fixups_range.1]
    }

    #[inline]
    pub fn pointer_fixups(&self) -> &[u8] {
        &self.data[self.pointer_fixups_range.0..self.pointer_fixups_range.1]
    }

    #[inline]
    #[allow(dead_code)]
    pub fn pointer_array_fixups(&self) -> &[u8] {
        &self.data[self.pointer_array_fixups_range.0..self.pointer_array_fixups_range.1]
    }

    #[inline]
    pub fn find_list(&self, class_name: &str) -> Option<&PhyrInstanceList> {
        self.lists.iter().find(|l| l.class_name == class_name)
    }

    #[inline]
    pub fn user_fixup_token(&self, one_based_idx: u32) -> Option<&str> {
        one_based_idx
            .checked_sub(1)
            .and_then(|i| self.user_fixups.get(i as usize))
            .map(|u| u.token.as_str())
    }

    #[inline]
    pub fn user_fixup_import_index(&self, one_based_idx: u32) -> Option<u16> {
        one_based_idx
            .checked_sub(1)
            .and_then(|i| self.user_fixups.get(i as usize))
            .and_then(|u| u.import_index)
    }
}

/// Decompresses (if gzipped) and parses a Sony PhyreEngine `PHYR` (`GCM\0`) container.
pub(crate) fn parse_phyr_container(data: &[u8]) -> Result<PhyrContainer> {
    let dec = maybe_gunzip(data)?;
    if dec.len() < PHYR_HEADER_MIN_SIZE || &dec[0..4] != PHYR_MAGIC {
        return Err(GfxError::InvalidGim("missing PHYR magic header".into()));
    }
    let header_size = read_u32_be(&dec, 0x04) as usize;
    if header_size < PHYR_HEADER_MIN_SIZE || header_size > dec.len() {
        return Err(GfxError::InvalidGim(format!(
            "invalid PHYR header_size 0x{header_size:x}"
        )));
    }
    if &dec[0x0c..0x10] != PHYR_PLATFORM_GCM {
        return Err(GfxError::InvalidGim(format!(
            "unsupported PHYR platform {:?} (expected GCM\\0)",
            &dec[0x0c..0x10]
        )));
    }

    let header = PhyrHeader {
        header_size,
        namespace_size: read_u32_be(&dec, 0x08) as usize,
        instance_list_count: read_u32_be(&dec, 0x10) as usize,
        array_fixup_size: read_u32_be(&dec, 0x14) as usize,
        array_fixup_count: read_u32_be(&dec, 0x18) as usize,
        pointer_fixup_size: read_u32_be(&dec, 0x1c) as usize,
        pointer_fixup_count: read_u32_be(&dec, 0x20) as usize,
        pointer_array_fixup_size: read_u32_be(&dec, 0x24) as usize,
        pointer_array_fixup_count: read_u32_be(&dec, 0x28) as usize,
        pointers_in_arrays_count: read_u32_be(&dec, 0x2c) as usize,
        user_fixup_count: read_u32_be(&dec, 0x30) as usize,
        user_fixup_data_size: read_u32_be(&dec, 0x34) as usize,
        total_data_size: read_u32_be(&dec, 0x38) as usize,
        header_class_instance_count: read_u32_be(&dec, 0x3c) as usize,
        header_class_child_count: read_u32_be(&dec, 0x40) as usize,
        vram_buffer_size: read_u32_be(&dec, 0x48) as usize,
    };

    let ns_end = header
        .header_size
        .checked_add(header.namespace_size)
        .ok_or_else(|| GfxError::InvalidGim("PHYR namespace overflow".into()))?;
    if ns_end > dec.len() {
        return Err(GfxError::InvalidGim("PHYR namespace truncated".into()));
    }
    if header.vram_buffer_size > dec.len() - ns_end {
        return Err(GfxError::InvalidGim(format!(
            "PHYR vram_buffer_size {} out of range",
            header.vram_buffer_size
        )));
    }
    let vram_start = dec.len() - header.vram_buffer_size;

    let classes = parse_packed_namespace(&dec[header.header_size..ns_end])?;

    let table_bytes = header
        .instance_list_count
        .checked_mul(INSTANCE_LIST_HEADER_SIZE)
        .ok_or_else(|| GfxError::InvalidGim("PHYR instance list table overflow".into()))?;
    let inst_table_end = ns_end
        .checked_add(table_bytes)
        .ok_or_else(|| GfxError::InvalidGim("PHYR instance list table overflow".into()))?;
    if inst_table_end > vram_start {
        return Err(GfxError::InvalidGim(
            "PHYR instance list headers truncated".into(),
        ));
    }

    let mut lists = Vec::with_capacity(header.instance_list_count);
    let mut cursor = inst_table_end;
    for i in 0..header.instance_list_count {
        let base = ns_end + i * INSTANCE_LIST_HEADER_SIZE;
        let class_id = read_u32_be(&dec, base);
        let count = read_u32_be(&dec, base + 0x04) as usize;
        let size = read_u32_be(&dec, base + 0x08) as usize;
        let objects_size = read_u32_be(&dec, base + 0x0c) as usize;
        let arrays_size = read_u32_be(&dec, base + 0x10) as usize;
        let pointers_in_arrays_count = read_u32_be(&dec, base + 0x14) as usize;
        let array_fixup_count = read_u32_be(&dec, base + 0x18) as usize;
        let pointer_fixup_count = read_u32_be(&dec, base + 0x1c) as usize;
        let pointer_array_fixup_count = read_u32_be(&dec, base + 0x20) as usize;

        let next_cursor = cursor.saturating_add(size);
        if next_cursor > vram_start {
            break;
        }
        let obj_end = cursor.saturating_add(objects_size).min(next_cursor);
        let arr_end = if objects_size == 0 && arrays_size == 0 && size > 0 {
            next_cursor
        } else {
            obj_end.saturating_add(arrays_size).min(next_cursor)
        };
        let class_name = class_id
            .checked_sub(1)
            .and_then(|idx| classes.get(idx as usize))
            .map(|c| c.name.clone())
            .unwrap_or_default();

        lists.push(PhyrInstanceList {
            index: i,
            class_id,
            class_name,
            count,
            size,
            objects_size,
            arrays_size,
            pointers_in_arrays_count,
            array_fixup_count,
            pointer_fixup_count,
            pointer_array_fixup_count,
            objects_range: (cursor, obj_end),
            arrays_range: (obj_end, arr_end),
        });
        cursor = next_cursor;
    }

    // Parse user fixup data/records and compressed fixup streams when present and in bounds.
    let mut user_fixups = Vec::new();
    let mut paf_range = (cursor, cursor);
    let mut pf_range = (cursor, cursor);
    let mut af_range = (cursor, cursor);

    let uf_data_end = cursor.saturating_add(header.user_fixup_data_size);
    let uf_recs_bytes = header
        .user_fixup_count
        .saturating_mul(USER_FIXUP_RECORD_SIZE);
    let uf_recs_end = uf_data_end.saturating_add(uf_recs_bytes);
    let hc_inst_bytes = header.header_class_instance_count.saturating_mul(4);
    let hc_child_bytes = header
        .header_class_child_count
        .saturating_mul(HEADER_CLASS_CHILD_SIZE);
    let fixups_start = uf_recs_end
        .saturating_add(hc_inst_bytes)
        .saturating_add(hc_child_bytes);

    if fixups_start <= vram_start {
        let uf_data = &dec[cursor..uf_data_end];
        user_fixups.reserve(header.user_fixup_count);
        for i in 0..header.user_fixup_count {
            let rec_off = uf_data_end + i * USER_FIXUP_RECORD_SIZE;
            let kind_or_type_id = read_u32_be(&dec, rec_off);
            let byte_len = read_u32_be(&dec, rec_off + 4);
            let data_off = read_u32_be(&dec, rec_off + 8) as usize;
            let (token, import_index) = if data_off < uf_data.len() {
                let end = data_off
                    .saturating_add(byte_len as usize)
                    .min(uf_data.len());
                let slice = &uf_data[data_off..end];
                let imp = if byte_len == 2 && slice.len() == 2 {
                    Some(u16::from_be_bytes([slice[0], slice[1]]))
                } else {
                    None
                };
                let tok = if imp.is_some() {
                    String::new()
                } else {
                    read_cstr_at(&uf_data[..end], data_off).unwrap_or_default()
                };
                (tok, imp)
            } else {
                (String::new(), None)
            };
            user_fixups.push(PhyrUserFixup {
                kind_or_type_id,
                byte_len,
                token,
                import_index,
            });
        }

        let paf_end = fixups_start.saturating_add(header.pointer_array_fixup_size);
        let pf_end = paf_end.saturating_add(header.pointer_fixup_size);
        let af_end = pf_end.saturating_add(header.array_fixup_size);
        if af_end <= vram_start {
            paf_range = (fixups_start, paf_end);
            pf_range = (paf_end, pf_end);
            af_range = (pf_end, af_end);
        }
    }

    Ok(PhyrContainer {
        data: dec.into_owned(),
        header,
        classes,
        lists,
        user_fixups,
        pointer_array_fixups_range: paf_range,
        pointer_fixups_range: pf_range,
        array_fixups_range: af_range,
        vram_range: (vram_start, vram_start + header.vram_buffer_size),
    })
}

fn parse_packed_namespace(ns: &[u8]) -> Result<Vec<PhyrClassDef>> {
    if ns.len() >= 32 && read_u32_be(ns, 0x00) == 0x0102_0304 {
        let type_count = read_u32_be(ns, 0x08) as usize;
        let class_count = read_u32_be(ns, 0x0c) as usize;
        let member_count = read_u32_be(ns, 0x10) as usize;
        let string_table_size = read_u32_be(ns, 0x14) as usize;
        if let Some(classes) = try_parse_ns_table(
            ns,
            32,
            type_count,
            4,
            class_count,
            36,
            8,
            member_count,
            24,
            string_table_size,
        ) {
            return Ok(classes);
        }
    }

    const LAYOUTS: &[(usize, usize, usize, usize, usize)] = &[
        (24, 4, 36, 8, 24),
        (24, 8, 36, 8, 24),
        (24, 4, 32, 8, 24),
        (24, 4, 36, 8, 20),
        (16, 4, 36, 8, 24),
        (16, 4, 28, 8, 20),
    ];

    for &(hdr_len, type_sz, class_sz, name_field_off, member_sz) in LAYOUTS {
        if ns.len() < hdr_len {
            continue;
        }
        let type_count = read_u32_be(ns, 0x00) as usize;
        let class_count = read_u32_be(ns, 0x04) as usize;
        let member_count = read_u32_be(ns, 0x08) as usize;
        let string_table_size = read_u32_be(ns, 0x0c) as usize;
        if let Some(classes) = try_parse_ns_table(
            ns,
            hdr_len,
            type_count,
            type_sz,
            class_count,
            class_sz,
            name_field_off,
            member_count,
            member_sz,
            string_table_size,
        ) {
            return Ok(classes);
        }
    }

    Err(GfxError::InvalidGim(
        "failed to parse PHYR packed namespace class table".into(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn try_parse_ns_table(
    ns: &[u8],
    hdr_len: usize,
    type_count: usize,
    type_sz: usize,
    class_count: usize,
    class_sz: usize,
    name_field_off: usize,
    member_count: usize,
    member_sz: usize,
    string_table_size: usize,
) -> Option<Vec<PhyrClassDef>> {
    let types_end = hdr_len.checked_add(type_count.checked_mul(type_sz)?)?;
    let classes_end = types_end.checked_add(class_count.checked_mul(class_sz)?)?;
    let members_end = classes_end.checked_add(member_count.checked_mul(member_sz)?)?;
    let str_end = members_end.checked_add(string_table_size)?;
    if str_end > ns.len() || class_count == 0 {
        return None;
    }
    let str_table = &ns[members_end..str_end];
    let mut classes = Vec::with_capacity(class_count);
    let mut m_cursor = classes_end;
    for ci in 0..class_count {
        let off = types_end + ci * class_sz;
        let base_id = read_u32_be(ns, off);
        let size_and_align = read_u32_be(ns, off + 4);
        let name_off = read_u32_be(ns, off + name_field_off) as usize;
        let num_members = if class_sz >= 16 {
            read_u32_be(ns, off + 12) as usize
        } else {
            0
        };
        let name = read_cstr_ident(str_table, name_off)?;
        let mut members = Vec::new();
        if member_sz == 24 && m_cursor.saturating_add(num_members * member_sz) <= members_end {
            members.reserve(num_members);
            for mi in 0..num_members {
                let mo = m_cursor + mi * 24;
                let m_noff = read_u32_be(ns, mo) as usize;
                let m_name = read_cstr_ident(str_table, m_noff).unwrap_or_default();
                members.push(PhyrMemberDef {
                    name: m_name,
                    type_id: read_u32_be(ns, mo + 4),
                    value_offset: read_u32_be(ns, mo + 8),
                    size_in_bytes: read_u32_be(ns, mo + 12),
                    flags: read_u32_be(ns, mo + 16),
                    array_count: read_u32_be(ns, mo + 20),
                });
            }
            m_cursor += num_members * 24;
        }
        classes.push(PhyrClassDef {
            name,
            base_id,
            size: (size_and_align & 0x0fff_ffff) as usize,
            members,
        });
    }
    Some(classes)
}

fn read_cstr_ident(str_table: &[u8], off: usize) -> Option<String> {
    if off >= str_table.len() {
        return None;
    }
    if off > 0 && str_table[off - 1] != 0 {
        return None;
    }
    let rest = &str_table[off..];
    let end = rest.iter().position(|&b| b == 0)?;
    if end == 0 || end > 128 {
        return None;
    }
    let slice = &rest[..end];
    if !slice.iter().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b':' | b'<' | b'>' | b'.' | b' ' | b'*' | b',' | b'&'
            )
    }) {
        return None;
    }
    Some(String::from_utf8_lossy(slice).into_owned())
}

/// Decoded per-field compressed array-fixup entry for one `PhyrInstanceList`.
#[derive(Debug, Clone)]
pub(crate) struct ArrayFixupField {
    /// Decoded field byte offset hint (`(field_tag >> 1)` when `field_tag` is odd).
    pub field_tag: u32,
    pub values: ArrayFixupValues,
}

#[derive(Debug, Clone)]
pub(crate) enum ArrayFixupValues {
    /// `(count, array_byte_offset)` per object (`flags == 0x00`).
    Pairs(Vec<(u32, usize)>),
    /// Per-object array offset (`flags == 0x08`, `0x09`, `0x0b`, `0x0c`), `None` if skipped/null.
    Offsets(Vec<Option<usize>>),
}

impl ArrayFixupField {
    #[inline]
    pub fn field_offset(&self) -> usize {
        (self.field_tag >> 1) as usize
    }

    pub fn offset_for(&self, elem_idx: usize) -> Option<usize> {
        match &self.values {
            ArrayFixupValues::Pairs(v) => v.get(elem_idx).map(|p| p.1),
            ArrayFixupValues::Offsets(v) => v.get(elem_idx).copied().flatten(),
        }
    }

    pub fn pair_for(&self, elem_idx: usize) -> Option<(u32, usize)> {
        match &self.values {
            ArrayFixupValues::Pairs(v) => v.get(elem_idx).copied(),
            ArrayFixupValues::Offsets(_) => None,
        }
    }
}

/// Decodes the compressed `array_fixups` stream across all instance lists.
///
/// Verified zero-byte exact across `.ags.phyre` and `.dae.phyre` assets (`flags` `0x00`, `0x08`,
/// `0x09` with modes `0x02`/`0x03`/`0x04`/`0x06`, `0x0b`, and `0x0c`).
pub(crate) fn decode_array_fixups(
    af: &[u8],
    lists: &[PhyrInstanceList],
) -> Vec<Vec<ArrayFixupField>> {
    let mut out = vec![Vec::new(); lists.len()];
    if af.is_empty() {
        return out;
    }

    let mut pos = 0usize;
    for list in lists {
        let mut rem = list.array_fixup_count;
        if rem == 0 {
            continue;
        }
        let count = list.count;
        while rem > 0 {
            if pos >= af.len() {
                return out;
            }
            let flags = af[pos];
            pos += 1;
            let Ok(ftag) = read_uleb128(af, &mut pos) else {
                return out;
            };

            match flags {
                0x00 => {
                    let mut pairs = Vec::with_capacity(count);
                    for _ in 0..count {
                        let Ok(cv) = read_uleb128(af, &mut pos) else {
                            return out;
                        };
                        let Ok(ov) = read_uleb128(af, &mut pos) else {
                            return out;
                        };
                        pairs.push((cv, ov as usize));
                    }
                    out[list.index].push(ArrayFixupField {
                        field_tag: ftag,
                        values: ArrayFixupValues::Pairs(pairs),
                    });
                    rem = rem.saturating_sub(count);
                }
                0x08 => {
                    let mut offs = Vec::with_capacity(count);
                    for _ in 0..count {
                        let Ok(ov) = read_uleb128(af, &mut pos) else {
                            return out;
                        };
                        offs.push(Some(ov as usize));
                    }
                    out[list.index].push(ArrayFixupField {
                        field_tag: ftag,
                        values: ArrayFixupValues::Offsets(offs),
                    });
                    rem = rem.saturating_sub(count);
                }
                0x09 => {
                    let mut offs = vec![None; count];
                    let mut covered = 0usize;
                    let mut write_cursor = 0usize;
                    while covered < count {
                        if pos >= af.len() {
                            return out;
                        }
                        let mode = af[pos];
                        pos += 1;
                        match mode {
                            0x03 => {
                                // Broadcast offset to all remaining elements.
                                let Ok(ov) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let Ok(_terminator) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                for slot in offs.iter_mut() {
                                    if slot.is_none() {
                                        *slot = Some(ov as usize);
                                    }
                                }
                                covered = count;
                            }
                            0x04 => {
                                // LSB-first bitmap selecting elements receiving `ov`.
                                let Ok(ov) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let bm_len = count.div_ceil(8);
                                if pos + bm_len > af.len() {
                                    return out;
                                }
                                let bm = &af[pos..pos + bm_len];
                                pos += bm_len;
                                let mut set_cnt = 0usize;
                                for (idx, slot) in offs.iter_mut().enumerate() {
                                    if (bm[idx >> 3] >> (idx & 7)) & 1 != 0 {
                                        *slot = Some(ov as usize);
                                        set_cnt += 1;
                                    }
                                }
                                if set_cnt == 0 {
                                    return out;
                                }
                                covered = covered.saturating_add(set_cnt);
                            }
                            0x02 => {
                                // Single element run.
                                let Ok(ov) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let Ok(idx_hint) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let Ok(_rem_hint) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let target = (idx_hint as usize).min(count.saturating_sub(1));
                                if target < offs.len() {
                                    offs[target] = Some(ov as usize);
                                }
                                write_cursor = target + 1;
                                covered = covered.saturating_add(1);
                            }
                            0x06 => {
                                // Strided run: `(ov, start_idx, stride, run_count)`.
                                let Ok(ov) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let Ok(start_idx) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let Ok(stride) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let Ok(rcnt) = read_uleb128(af, &mut pos) else {
                                    return out;
                                };
                                let step = (stride as usize).max(1);
                                let mut idx = start_idx as usize;
                                for _ in 0..rcnt {
                                    if idx < offs.len() {
                                        offs[idx] = Some(ov as usize);
                                    }
                                    idx = idx.saturating_add(step);
                                }
                                if rcnt == 0 {
                                    return out;
                                }
                                let _ = write_cursor;
                                covered = covered.saturating_add(rcnt as usize);
                            }
                            _ => return out,
                        }
                    }
                    out[list.index].push(ArrayFixupField {
                        field_tag: ftag,
                        values: ArrayFixupValues::Offsets(offs),
                    });
                    rem = rem.saturating_sub(count);
                }
                0x0b => {
                    let Ok(skip_cnt) = read_uleb128(af, &mut pos) else {
                        return out;
                    };
                    let mut skipped = vec![false; count];
                    for _ in 0..skip_cnt {
                        let Ok(si) = read_uleb128(af, &mut pos) else {
                            return out;
                        };
                        if (si as usize) < count {
                            skipped[si as usize] = true;
                        }
                    }
                    let take = count.saturating_sub(skip_cnt as usize);
                    let mut offs = vec![None; count];
                    for (idx, is_skip) in skipped.iter().enumerate() {
                        if !*is_skip {
                            let Ok(ov) = read_uleb128(af, &mut pos) else {
                                return out;
                            };
                            offs[idx] = Some(ov as usize);
                        }
                    }
                    out[list.index].push(ArrayFixupField {
                        field_tag: ftag,
                        values: ArrayFixupValues::Offsets(offs),
                    });
                    rem = rem.saturating_sub(take.max(1));
                }
                0x0c => {
                    let bm_len = count.div_ceil(8);
                    if pos + bm_len > af.len() {
                        return out;
                    }
                    let bm = &af[pos..pos + bm_len];
                    pos += bm_len;
                    let mut offs = vec![None; count];
                    let mut nset = 0usize;
                    for (idx, slot) in offs.iter_mut().enumerate() {
                        if (bm[idx >> 3] >> (idx & 7)) & 1 != 0 {
                            let Ok(ov) = read_uleb128(af, &mut pos) else {
                                return out;
                            };
                            *slot = Some(ov as usize);
                            nset += 1;
                        }
                    }
                    out[list.index].push(ArrayFixupField {
                        field_tag: ftag,
                        values: ArrayFixupValues::Offsets(offs),
                    });
                    rem = rem.saturating_sub(nset.max(1));
                }
                _ => return out,
            }
        }
    }

    out
}

/// Reads a standard unsigned LEB128 integer from `buf` starting at `*pos`.
pub(crate) fn read_uleb128(buf: &[u8], pos: &mut usize) -> Result<u32> {
    let mut val = 0u32;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= u32::from(b & 0x7f) << shift;
        if (b & 0x80) == 0 {
            return Ok(val);
        }
        shift += 7;
        if shift >= 35 {
            return Err(GfxError::InvalidGim("PHYR ULEB128 overflow".into()));
        }
    }
    Err(GfxError::InvalidGim(
        "unexpected EOF reading PHYR ULEB128".into(),
    ))
}

/// Encodes a `u32` as unsigned LEB128 (used by synthetic test builders).
#[allow(dead_code)]
pub(crate) fn write_uleb128(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut b = (val & 0x7f) as u8;
        val >>= 7;
        if val != 0 {
            b |= 0x80;
        }
        out.push(b);
        if val == 0 {
            break;
        }
    }
}

pub(crate) fn read_cstr_at(buf: &[u8], off: usize) -> Option<String> {
    if off >= buf.len() {
        return None;
    }
    let rest = &buf[off..];
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

#[inline]
pub(crate) fn read_u16_be(data: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([data[off], data[off + 1]])
}

#[inline]
pub(crate) fn read_u32_be(data: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

#[inline]
pub(crate) fn read_i32_be(data: &[u8], off: usize) -> i32 {
    i32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

#[inline]
pub(crate) fn read_f32_be(data: &[u8], off: usize) -> f32 {
    f32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

#[inline]
pub(crate) fn read_mat4_be(data: &[u8], off: usize) -> Mat4 {
    let mut m = [0.0f32; 16];
    for (i, slot) in m.iter_mut().enumerate() {
        *slot = read_f32_be(data, off + i * 4);
    }
    m
}

// ============================================================================
// Row-major, row-vector 4x4 matrix & TRS math (`v' = v * M`, trans = [12,13,14])
// ============================================================================

/// Row-major `4×4` matrix following PhyreEngine's row-vector convention (`v' = v * M`,
/// translation stored in row 3 at indices `[12, 13, 14]`).
pub type Mat4 = [f32; 16];

/// Decomposed local TRS transform with quaternion `[x, y, z, w]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhyreTransform {
    pub translation: [f32; 3],
    /// Unit quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Default for PhyreTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl PhyreTransform {
    pub const IDENTITY: Self = Self {
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };

    /// Builds a row-major, row-vector matrix `Scale(s) * Rot(q) * Translate(t)`.
    #[inline]
    pub fn to_mat4(&self) -> Mat4 {
        mat4_from_trs(self.translation, self.rotation, self.scale)
    }

    /// Decomposes a row-major affine matrix into `(translation, unit_quat_xyzw, scale)`.
    #[inline]
    pub fn from_mat4(m: &Mat4) -> Self {
        decompose_mat4_to_trs(m)
    }
}

/// Returns the `4×4` identity matrix.
#[inline]
pub const fn mat4_identity() -> Mat4 {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

/// Multiplies two row-major matrices (`a * b`). In row-vector convention,
/// `v * (a * b) == (v * a) * b`, so `local * parent` gives world space.
#[inline]
pub fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0f32; 16];
    for row in 0..4 {
        let r = row * 4;
        for col in 0..4 {
            out[r + col] = a[r] * b[col]
                + a[r + 1] * b[4 + col]
                + a[r + 2] * b[8 + col]
                + a[r + 3] * b[12 + col];
        }
    }
    out
}

/// Transforms a 3D point `[x, y, z, 1.0] * m`.
#[inline]
pub fn mat4_transform_point(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        p[0] * m[0] + p[1] * m[4] + p[2] * m[8] + m[12],
        p[0] * m[1] + p[1] * m[5] + p[2] * m[9] + m[13],
        p[0] * m[2] + p[1] * m[6] + p[2] * m[10] + m[14],
    ]
}

/// Transforms a 3D direction vector `[x, y, z, 0.0] * m` (ignoring translation).
#[inline]
pub fn mat4_transform_vector(m: &Mat4, v: [f32; 3]) -> [f32; 3] {
    [
        v[0] * m[0] + v[1] * m[4] + v[2] * m[8],
        v[0] * m[1] + v[1] * m[5] + v[2] * m[9],
        v[0] * m[2] + v[1] * m[6] + v[2] * m[10],
    ]
}

/// Builds a row-major, row-vector rotation matrix from unit quaternion `[x, y, z, w]`
/// such that `v_row * M == q * v * q⁻¹`.
#[inline]
pub fn quat_to_mat4_row(q: [f32; 4]) -> Mat4 {
    let [x, y, z, w] = quat_normalize(q);
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let xw = x * w;
    let yw = y * w;
    let zw = z * w;
    [
        1.0 - 2.0 * (yy + zz),
        2.0 * (xy + zw),
        2.0 * (xz - yw),
        0.0,
        2.0 * (xy - zw),
        1.0 - 2.0 * (xx + zz),
        2.0 * (yz + xw),
        0.0,
        2.0 * (xz + yw),
        2.0 * (yz - xw),
        1.0 - 2.0 * (xx + yy),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

/// Builds `Scale(s) * Rot(q) * Translate(t)` in row-major row-vector layout.
#[inline]
pub fn mat4_from_trs(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> Mat4 {
    let mut m = quat_to_mat4_row(q);
    m[0] *= s[0];
    m[1] *= s[0];
    m[2] *= s[0];
    m[4] *= s[1];
    m[5] *= s[1];
    m[6] *= s[1];
    m[8] *= s[2];
    m[9] *= s[2];
    m[10] *= s[2];
    m[12] = t[0];
    m[13] = t[1];
    m[14] = t[2];
    m[15] = 1.0;
    m
}

/// Decomposes a row-major affine matrix into translation, normalized `[x, y, z, w]` quaternion, and scale.
pub fn decompose_mat4_to_trs(m: &Mat4) -> PhyreTransform {
    let translation = [m[12], m[13], m[14]];
    let r0 = [m[0], m[1], m[2]];
    let r1 = [m[4], m[5], m[6]];
    let r2 = [m[8], m[9], m[10]];
    let mut sx = vec3_len(r0);
    let sy = vec3_len(r1);
    let sz = vec3_len(r2);

    // Handle reflections via negative X scale if determinant is negative.
    let det = dot3(r0, cross3(r1, r2));
    if det < 0.0 {
        sx = -sx;
    }

    let inv_sx = if sx.abs() > 1e-7 { 1.0 / sx } else { 0.0 };
    let inv_sy = if sy.abs() > 1e-7 { 1.0 / sy } else { 0.0 };
    let inv_sz = if sz.abs() > 1e-7 { 1.0 / sz } else { 0.0 };

    // Normalized row-major rotation matrix R (R[row][col] = m_row_col).
    let m00 = r0[0] * inv_sx;
    let m01 = r0[1] * inv_sx;
    let m02 = r0[2] * inv_sx;
    let m10 = r1[0] * inv_sy;
    let m11 = r1[1] * inv_sy;
    let m12 = r1[2] * inv_sy;
    let m20 = r2[0] * inv_sz;
    let m21 = r2[1] * inv_sz;
    let m22 = r2[2] * inv_sz;

    // For row-vector layout:
    //   m01 - m10 = 4*z*w,  m20 - m02 = 4*y*w,  m12 - m21 = 4*x*w
    //   m01 + m10 = 4*x*y,  m02 + m20 = 4*x*z,  m12 + m21 = 4*y*z
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m12 - m21) / s, (m20 - m02) / s, (m01 - m10) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).max(1e-12).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m12 - m21) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).max(1e-12).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m20 - m02) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).max(1e-12).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m01 - m10) / s]
    };

    PhyreTransform {
        translation,
        rotation: quat_normalize(q),
        scale: [sx, sy, sz],
    }
}

/// Builds a row-major Y-axis rotation + uniform scale + translation model matrix.
pub fn mat4_from_offset_yaw_scale(offset: [f32; 3], yaw_rad: f32, scale: f32) -> Mat4 {
    let (s, c) = yaw_rad.sin_cos();
    // Row-vector Y rotation: [x,y,z] -> [x*cos + z*sin, y, -x*sin + z*cos]
    [
        c * scale,
        0.0,
        -s * scale,
        0.0,
        0.0,
        scale,
        0.0,
        0.0,
        s * scale,
        0.0,
        c * scale,
        0.0,
        offset[0],
        offset[1],
        offset[2],
        1.0,
    ]
}

/// Linearly interpolates two `vec3` values.
#[inline]
pub fn vec3_lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Normalizes a quaternion `[x, y, z, w]`, returning identity `[0, 0, 0, 1]` on zero length.
#[inline]
pub fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq <= 1e-12 || !len_sq.is_finite() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let inv = 1.0 / len_sq.sqrt();
    [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
}

/// Shortest-arc spherical linear interpolation (`dot < 0` flips `b`) for `[x, y, z, w]` quaternions.
#[inline]
pub fn quat_slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let qa = quat_normalize(a);
    let mut qb = quat_normalize(b);
    let mut dot = qa[0] * qb[0] + qa[1] * qb[1] + qa[2] * qb[2] + qa[3] * qb[3];
    if dot < 0.0 {
        dot = -dot;
        qb = [-qb[0], -qb[1], -qb[2], -qb[3]];
    }
    let dot = dot.clamp(0.0, 1.0);
    if dot > 0.9995 {
        return quat_normalize([
            qa[0] + (qb[0] - qa[0]) * t,
            qa[1] + (qb[1] - qa[1]) * t,
            qa[2] + (qb[2] - qa[2]) * t,
            qa[3] + (qb[3] - qa[3]) * t,
        ]);
    }
    let theta_0 = dot.acos();
    let sin_theta_0 = theta_0.sin();
    let theta = theta_0 * t;
    let sin_theta = theta.sin();
    let s0 = theta.cos() - dot * sin_theta / sin_theta_0;
    let s1 = sin_theta / sin_theta_0;
    quat_normalize([
        s0 * qa[0] + s1 * qb[0],
        s0 * qa[1] + s1 * qb[1],
        s0 * qa[2] + s1 * qb[2],
        s0 * qa[3] + s1 * qb[3],
    ])
}

#[inline]
pub(crate) fn vec3_len(v: [f32; 3]) -> f32 {
    dot3(v, v).sqrt()
}

#[inline]
pub(crate) fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub(crate) fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub(crate) fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = dot3(v, v).sqrt();
    if len <= 1e-6 || !len.is_finite() {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}
