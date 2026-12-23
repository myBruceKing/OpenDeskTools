use super::{ClipboardFiles, ClipboardImage};
use crate::infrastructure::clipboard::{MAX_CLIPBOARD_FILES, MAX_CLIPBOARD_FILE_PATH_UNITS};
use crate::infrastructure::image::{
    MAX_IMAGE_HEIGHT, MAX_IMAGE_PIXELS, MAX_IMAGE_WIDTH, MAX_RGBA_BYTES,
};

pub(super) const MAX_CLIPBOARD_BLOCK_BYTES: usize = 128 * 1024 * 1024;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

pub(super) fn parse_hdrop(bytes: &[u8]) -> Result<ClipboardFiles, ()> {
    if bytes.len() < 22 || bytes.len() > MAX_CLIPBOARD_BLOCK_BYTES {
        return Err(());
    }
    let offset = usize::try_from(read_u32(bytes, 0)?).map_err(|_| ())?;
    if offset < 20 || offset >= bytes.len() || offset % 2 != 0 || read_u32(bytes, 16)? == 0 {
        return Err(());
    }
    let payload = bytes.get(offset..).ok_or(())?;
    if payload.len() < 4 || payload.len() % 2 != 0 {
        return Err(());
    }
    let units = payload
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect::<Vec<_>>();
    if units.len() < 2 || units[units.len() - 2..] != [0, 0] {
        return Err(());
    }
    let mut paths = Vec::new();
    let mut start = 0_usize;
    while start < units.len() {
        let relative_end = units[start..]
            .iter()
            .position(|unit| *unit == 0)
            .ok_or(())?;
        if relative_end == 0 {
            break;
        }
        if relative_end > MAX_CLIPBOARD_FILE_PATH_UNITS || paths.len() >= MAX_CLIPBOARD_FILES {
            return Err(());
        }
        let end = start.checked_add(relative_end).ok_or(())?;
        paths.push(units[start..end].to_vec());
        start = end.checked_add(1).ok_or(())?;
    }
    if paths.is_empty() || start + 1 != units.len() {
        return Err(());
    }
    Ok(ClipboardFiles { paths })
}

pub(super) fn parse_png(bytes: &[u8]) -> Result<ClipboardImage, ()> {
    if bytes.len() < 8 || bytes.len() > MAX_CLIPBOARD_BLOCK_BYTES {
        return Err(());
    }
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|_| ())?;
    let width = reader.info().width;
    let height = reader.info().height;
    let pixels = u64::from(width).checked_mul(u64::from(height)).ok_or(())?;
    if width > MAX_IMAGE_WIDTH || height > MAX_IMAGE_HEIGHT || pixels > MAX_IMAGE_PIXELS {
        return Err(());
    }
    let output_size = reader.output_buffer_size();
    if output_size > MAX_RGBA_BYTES {
        return Err(());
    }
    let mut decoded = vec![0_u8; output_size];
    let output = reader.next_frame(&mut decoded).map_err(|_| ())?;
    decoded.truncate(output.buffer_size());
    let rgba = match output.color_type {
        png::ColorType::Rgba => decoded,
        png::ColorType::Rgb => decoded
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
        png::ColorType::Grayscale => decoded
            .into_iter()
            .flat_map(|value| [value, value, value, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => decoded
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
            .collect(),
        png::ColorType::Indexed => return Err(()),
    };
    let expected = usize::try_from(pixels.checked_mul(4).ok_or(())?).map_err(|_| ())?;
    if rgba.len() != expected {
        return Err(());
    }
    Ok(ClipboardImage {
        width,
        height,
        rgba,
    })
}

pub(super) fn parse_dib(bytes: Vec<u8>) -> Result<ClipboardImage, ()> {
    if bytes.len() < 40 || bytes.len() > MAX_CLIPBOARD_BLOCK_BYTES {
        return Err(());
    }
    let header_size = usize::try_from(read_u32(&bytes, 0)?).map_err(|_| ())?;
    if !matches!(header_size, 40 | 52 | 56 | 108 | 124) || header_size > bytes.len() {
        return Err(());
    }
    let width_i = read_i32(&bytes, 4)?;
    let height_i = read_i32(&bytes, 8)?;
    if width_i <= 0 || height_i == 0 {
        return Err(());
    }
    let width = u32::try_from(width_i).map_err(|_| ())?;
    let height = height_i.unsigned_abs();
    if width > MAX_IMAGE_WIDTH || height > MAX_IMAGE_HEIGHT {
        return Err(());
    }
    let pixels = u64::from(width).checked_mul(u64::from(height)).ok_or(())?;
    if pixels > MAX_IMAGE_PIXELS {
        return Err(());
    }
    if read_u16(&bytes, 12)? != 1 {
        return Err(());
    }
    let bit_count = read_u16(&bytes, 14)?;
    if bit_count != 24 && bit_count != 32 {
        return Err(());
    }
    let compression = read_u32(&bytes, 16)?;
    if compression != BI_RGB && compression != BI_BITFIELDS {
        return Err(());
    }
    if read_u32(&bytes, 32)? != 0 {
        return Err(());
    }
    if header_size >= 124 {
        const PROFILE_LINKED: u32 = 0x4c49_4e4b;
        const PROFILE_EMBEDDED: u32 = 0x4d42_4544;
        let color_space_type = read_u32(&bytes, 56)?;
        let profile_offset = read_u32(&bytes, 112)?;
        let profile_size = read_u32(&bytes, 116)?;
        if matches!(color_space_type, PROFILE_LINKED | PROFILE_EMBEDDED)
            || profile_offset != 0
            || profile_size != 0
        {
            return Err(());
        }
    }

    let mut pixel_offset = header_size;
    let masks = if compression == BI_BITFIELDS {
        let masks_offset = 40;
        let required = if header_size >= 52 {
            52
        } else {
            header_size.checked_add(12).ok_or(())?
        };
        if bytes.len() < required {
            return Err(());
        }
        if header_size < 52 {
            pixel_offset = required;
        }
        let red = read_u32(&bytes, masks_offset)?;
        let green = read_u32(&bytes, masks_offset + 4)?;
        let blue = read_u32(&bytes, masks_offset + 8)?;
        let alpha = if header_size >= 56 {
            read_u32(&bytes, masks_offset + 12)?
        } else {
            0
        };
        validate_masks(red, green, blue, alpha, bit_count)?;
        Some((red, green, blue, alpha))
    } else {
        None
    };
    let row_bits = usize::try_from(width)
        .map_err(|_| ())?
        .checked_mul(bit_count as usize)
        .ok_or(())?;
    let stride = row_bits
        .checked_add(31)
        .ok_or(())?
        .checked_div(32)
        .ok_or(())?
        .checked_mul(4)
        .ok_or(())?;
    let data_size = stride.checked_mul(height as usize).ok_or(())?;
    let end = pixel_offset.checked_add(data_size).ok_or(())?;
    if end > bytes.len() {
        return Err(());
    }
    let rgba_len = usize::try_from(pixels.checked_mul(4).ok_or(())?).map_err(|_| ())?;
    if rgba_len > MAX_RGBA_BYTES {
        return Err(());
    }
    let mut rgba = vec![0_u8; rgba_len];
    let bytes_per_pixel = usize::from(bit_count / 8);
    let row_bytes = (width as usize).checked_mul(bytes_per_pixel).ok_or(())?;
    let rgba_stride = (width as usize).checked_mul(4).ok_or(())?;
    for (output_y, output) in rgba.chunks_exact_mut(rgba_stride).enumerate() {
        let source_y = if height_i > 0 {
            height as usize - 1 - output_y
        } else {
            output_y
        };
        let start = source_y.checked_mul(stride).ok_or(())?;
        let row = bytes[pixel_offset..end]
            .get(start..start.checked_add(row_bytes).ok_or(())?)
            .ok_or(())?;
        match (bit_count, masks) {
            (32, Some((0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000))) => {
                crate::infrastructure::image::copy_swapping_red_blue(row, output);
            }
            (32, None | Some((0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0))) => {
                for (&[b, g, r, _], dst) in row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(output.as_chunks_mut::<4>().0)
                {
                    *dst = [r, g, b, 255];
                }
            }
            (_, None) => {
                for (&[b, g, r], dst) in row
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(output.as_chunks_mut::<4>().0)
                {
                    *dst = [r, g, b, 255];
                }
            }
            (_, Some((red, green, blue, alpha))) => {
                for (pixel, dst) in row
                    .chunks_exact(bytes_per_pixel)
                    .zip(output.as_chunks_mut::<4>().0)
                {
                    let raw = u32::from_le_bytes([
                        pixel[0],
                        pixel[1],
                        pixel[2],
                        pixel.get(3).copied().unwrap_or(0),
                    ]);
                    *dst = [
                        mask_component(raw, red)?,
                        mask_component(raw, green)?,
                        mask_component(raw, blue)?,
                        if alpha == 0 {
                            255
                        } else {
                            mask_component(raw, alpha)?
                        },
                    ];
                }
            }
        }
    }
    Ok(ClipboardImage {
        width,
        height,
        rgba,
    })
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, ()> {
    let value = bytes
        .get(offset..offset.checked_add(2).ok_or(())?)
        .ok_or(())?;
    Ok(u16::from_le_bytes([value[0], value[1]]))
}
fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, ()> {
    let value = bytes
        .get(offset..offset.checked_add(4).ok_or(())?)
        .ok_or(())?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}
fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, ()> {
    read_u32(bytes, offset).map(|value| i32::from_le_bytes(value.to_le_bytes()))
}
fn validate_masks(red: u32, green: u32, blue: u32, alpha: u32, bits: u16) -> Result<(), ()> {
    if red == 0
        || green == 0
        || blue == 0
        || red & green != 0
        || red & blue != 0
        || green & blue != 0
        || alpha & (red | green | blue) != 0
    {
        return Err(());
    }
    let valid_bits = if bits == 32 {
        u32::MAX
    } else {
        (1_u32 << bits) - 1
    };
    if (red | green | blue | alpha) & !valid_bits != 0 {
        return Err(());
    }
    for mask in [red, green, blue, alpha] {
        if mask != 0 {
            let shifted = mask >> mask.trailing_zeros();
            if shifted & shifted.wrapping_add(1) != 0 {
                return Err(());
            }
        }
    }
    Ok(())
}
fn mask_component(raw: u32, mask: u32) -> Result<u8, ()> {
    if mask == 0 {
        return Err(());
    }
    let shift = mask.trailing_zeros();
    let maximum = mask >> shift;
    let value = (raw & mask) >> shift;
    u8::try_from((u64::from(value) * 255 + u64::from(maximum) / 2) / u64::from(maximum))
        .map_err(|_| ())
}

#[cfg(test)]
pub(super) mod fixtures {
    pub fn dib_header(
        width: i32,
        height: i32,
        bits: u16,
        compression: u32,
        header_size: u32,
    ) -> Vec<u8> {
        let mut bytes = vec![0_u8; header_size as usize];
        bytes[0..4].copy_from_slice(&header_size.to_le_bytes());
        bytes[4..8].copy_from_slice(&width.to_le_bytes());
        bytes[8..12].copy_from_slice(&height.to_le_bytes());
        bytes[12..14].copy_from_slice(&1_u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&bits.to_le_bytes());
        bytes[16..20].copy_from_slice(&compression.to_le_bytes());
        bytes
    }

    pub fn one_pixel_png(rgba: [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&rgba).unwrap();
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::{dib_header, one_pixel_png};
    use super::*;

    fn hdrop(paths: &[&str]) -> Vec<u8> {
        let mut bytes = vec![0_u8; 20];
        bytes[0..4].copy_from_slice(&20_u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1_u32.to_le_bytes());
        for path in paths {
            for unit in path.encode_utf16().chain(std::iter::once(0)) {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
        }
        bytes.extend_from_slice(&0_u16.to_le_bytes());
        bytes
    }

    #[test]
    fn wide_hdrop_parser_accepts_single_and_multiple_files_and_rejects_malformed_blocks() {
        let single = parse_hdrop(&hdrop(&[r"C:\notes.txt"])).unwrap();
        assert_eq!(
            single.paths,
            vec![r"C:\notes.txt".encode_utf16().collect::<Vec<_>>()]
        );
        let multiple = parse_hdrop(&hdrop(&[r"C:\one.txt", r"D:\two.png"])).unwrap();
        assert_eq!(multiple.paths.len(), 2);

        let mut ansi = hdrop(&[r"C:\one.txt"]);
        ansi[16..20].copy_from_slice(&0_u32.to_le_bytes());
        assert!(parse_hdrop(&ansi).is_err());
        let mut bad_offset = hdrop(&[r"C:\one.txt"]);
        bad_offset[0..4].copy_from_slice(&21_u32.to_le_bytes());
        assert!(parse_hdrop(&bad_offset).is_err());
        let mut unterminated = hdrop(&[r"C:\one.txt"]);
        unterminated.truncate(unterminated.len() - 2);
        assert!(parse_hdrop(&unterminated).is_err());
        assert!(parse_hdrop(&[0_u8; 20]).is_err());
    }

    #[test]
    fn dib_24_stride_and_bottom_up_rows_decode_to_top_down_rgba() {
        let mut dib = dib_header(2, 2, 24, BI_RGB, 40);
        dib.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]);
        dib.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        let image = parse_dib(dib).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(
            image.rgba,
            vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]
        );
    }

    #[test]
    fn dib_top_down_and_32_bitfields_masks_decode_correctly() {
        let mut top_down = dib_header(1, -2, 24, BI_RGB, 40);
        top_down.extend_from_slice(&[0, 0, 255, 0]);
        top_down.extend_from_slice(&[255, 0, 0, 0]);
        assert_eq!(
            parse_dib(top_down).unwrap().rgba,
            vec![255, 0, 0, 255, 0, 0, 255, 255]
        );

        let mut masked = dib_header(1, 1, 32, BI_BITFIELDS, 56);
        masked[40..44].copy_from_slice(&0x0000_00ff_u32.to_le_bytes());
        masked[44..48].copy_from_slice(&0x0000_ff00_u32.to_le_bytes());
        masked[48..52].copy_from_slice(&0x00ff_0000_u32.to_le_bytes());
        masked[52..56].copy_from_slice(&0xff00_0000_u32.to_le_bytes());
        masked.extend_from_slice(&0x8040_2010_u32.to_le_bytes());
        assert_eq!(parse_dib(masked).unwrap().rgba, vec![16, 32, 64, 128]);
    }

    #[test]
    fn standard_32_bit_dib_uses_alpha_only_when_its_mask_is_present() {
        for (compression, alpha) in [
            (BI_RGB, 0),
            (BI_BITFIELDS, 0),
            (BI_BITFIELDS, 0xff00_0000u32),
        ] {
            for height in [-2, 2] {
                let mut dib = dib_header(1, height, 32, compression, 56);
                for (field, value) in dib[40..56].as_chunks_mut::<4>().0.iter_mut().zip([
                    0x00ff_0000,
                    0x0000_ff00,
                    0x0000_00ff,
                    alpha,
                ]) {
                    field.copy_from_slice(&value.to_le_bytes());
                }
                dib.extend_from_slice(&[16, 32, 48, 0, 64, 80, 96, 128]);
                let first = [48, 32, 16, if alpha == 0 { 255 } else { 0 }];
                let second = [96, 80, 64, if alpha == 0 { 255 } else { 128 }];
                let expected = if height < 0 {
                    [first, second]
                } else {
                    [second, first]
                };
                assert_eq!(parse_dib(dib).unwrap().rgba, expected.concat());
            }
        }
    }

    #[test]
    fn dib_rejects_short_headers_bad_masks_and_dimension_bombs_without_allocating() {
        assert!(parse_dib(vec![0; 39]).is_err());
        for (width, height) in [(16_385, 1), (1, 16_385), (16_384, 16_384)] {
            assert!(parse_dib(dib_header(width, height, 32, BI_RGB, 40)).is_err());
        }
        let mut bad_masks = dib_header(1, 1, 32, BI_BITFIELDS, 56);
        bad_masks[40..44].copy_from_slice(&0xff_u32.to_le_bytes());
        bad_masks[44..48].copy_from_slice(&0xff_u32.to_le_bytes());
        bad_masks[48..52].copy_from_slice(&0xff0000_u32.to_le_bytes());
        bad_masks.extend_from_slice(&0_u32.to_le_bytes());
        assert!(parse_dib(bad_masks).is_err());
        let mut truncated = dib_header(100, 100, 24, BI_RGB, 40);
        truncated.extend_from_slice(&[0; 8]);
        assert!(parse_dib(truncated).is_err());

        let mut forged_color_table = dib_header(1, 1, 24, BI_RGB, 40);
        forged_color_table[32..36].copy_from_slice(&1_u32.to_le_bytes());
        forged_color_table.extend_from_slice(&[10, 20, 30, 0, 1, 2, 3, 0]);
        assert!(parse_dib(forged_color_table).is_err());

        let mut forged_profile = dib_header(1, 1, 32, BI_RGB, 124);
        forged_profile[112..116].copy_from_slice(&124_u32.to_le_bytes());
        forged_profile[116..120].copy_from_slice(&4_u32.to_le_bytes());
        forged_profile.extend_from_slice(&[9, 9, 9, 9, 3, 2, 1, 0]);
        assert!(parse_dib(forged_profile).is_err());

        let mut linked_profile = dib_header(1, 1, 32, BI_RGB, 124);
        linked_profile[56..60].copy_from_slice(&0x4c49_4e4b_u32.to_le_bytes());
        linked_profile.extend_from_slice(&[3, 2, 1, 0]);
        assert!(parse_dib(linked_profile).is_err());
    }

    #[test]
    fn registered_png_decoder_preserves_alpha() {
        let image = parse_png(&one_pixel_png([7, 8, 9, 10])).unwrap();
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(image.rgba, vec![7, 8, 9, 10]);
    }
}
