// Extract the encapsulated data from a BER/DER CMS SignedData container.
// This parses the container only. It does not establish signer trust.

const SIGNED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02];
const DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];

// CMS permits BER lengths, including non-minimal definite lengths and
// indefinite constructed values. Never scan certificates or signatures for XML.
fn take<'a>(input: &mut &'a [u8], tag: u8) -> Result<&'a [u8], String> {
    take_depth(input, tag, 0)
}

fn take_depth<'a>(input: &mut &'a [u8], tag: u8, depth: usize) -> Result<&'a [u8], String> {
    if depth > 32 { return Err("CMS nesting too deep".into()); }
    let bytes = *input;
    if bytes.len() < 2 || bytes[0] != tag {
        return Err(format!("expected tag 0x{tag:02X}, got {}",
            bytes.first().map_or_else(|| "end of input".into(), |b| format!("0x{b:02X}"))));
    }
    let first = bytes[1];
    if first == 0x80 {
        if tag & 0x20 == 0 { return Err("indefinite primitive CMS value".into()); }
        let mut rest = &bytes[2..];
        loop {
            if rest.starts_with(&[0, 0]) {
                let len = bytes.len() - rest.len() - 2;
                *input = &rest[2..];
                return Ok(&bytes[2..2 + len]);
            }
            let next = *rest.first().ok_or("unterminated CMS value")?;
            if next == 0 || next & 0x1f == 0x1f { return Err("invalid CMS tag".into()); }
            take_depth(&mut rest, next, depth + 1)?;
        }
    }
    let (header, len) = if first < 0x80 {
        (2, usize::from(first))
    } else {
        let n = usize::from(first & 0x7f);
        if n == 0 || n > std::mem::size_of::<usize>() || bytes.len() < 2 + n {
            return Err("invalid CMS length".into());
        }
        let mut len = 0usize;
        for &b in &bytes[2..2 + n] {
            len = len.checked_mul(256).and_then(|v| v.checked_add(usize::from(b)))
                .ok_or("CMS length overflow")?;
        }
        (2 + n, len)
    };
    let end = header.checked_add(len).ok_or("CMS length overflow")?;
    if end > bytes.len() { return Err("truncated CMS value".into()); }
    *input = &bytes[end..];
    Ok(&bytes[header..end])
}

fn octets(input: &mut &[u8], output: &mut Vec<u8>, depth: usize) -> Result<(), String> {
    if depth > 32 { return Err("CMS octet nesting too deep".into()); }
    match input.first() {
        Some(0x04) => output.extend_from_slice(take(input, 0x04)?),
        Some(0x24) => {
            let mut chunks = take(input, 0x24)?;
            while !chunks.is_empty() { octets(&mut chunks, output, depth + 1)?; }
        }
        _ => return Err("expected CMS octet string".into()),
    }
    Ok(())
}

pub fn content(record: &[u8]) -> Result<Vec<u8>, String> {
    fn extract(record: &[u8]) -> Result<Vec<u8>, String> {
        let mut outer = record;
        let mut info = take(&mut outer, 0x30)?;
        if !outer.is_empty() { return Err("trailing CMS data".into()); }
        if take(&mut info, 0x06)? != SIGNED_DATA { return Err("CMS is not SignedData".into()); }
        let mut explicit = take(&mut info, 0xa0)?;
        if !info.is_empty() { return Err("trailing ContentInfo data".into()); }
        let mut signed = take(&mut explicit, 0x30)?;
        if !explicit.is_empty() { return Err("trailing SignedData wrapper".into()); }
        take(&mut signed, 0x02)?; // version
        take(&mut signed, 0x31)?; // digestAlgorithms
        let mut encapsulated = take(&mut signed, 0x30)?;
        if take(&mut encapsulated, 0x06)? != DATA { return Err("CMS content is not data".into()); }
        let mut wrapped = take(&mut encapsulated, 0xa0)?;
        if !encapsulated.is_empty() { return Err("trailing encapsulated content".into()); }
        let mut payload = Vec::new();
        octets(&mut wrapped, &mut payload, 0)?;
        if !wrapped.is_empty() { return Err("trailing CMS octet data".into()); }
        // Certificates and signerInfos remain in the container, untouched.
        Ok(payload)
    }
    extract(record).map_err(|e| format!("invalid AIDV CMS: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if body.len() < 128 { out.push(body.len() as u8); }
        else if body.len() < 256 { out.extend([0x81, body.len() as u8]); }
        else { out.extend([0x82, (body.len() >> 8) as u8, body.len() as u8]); }
        out.extend(body);
        out
    }

    fn cms(payload: &[u8]) -> Vec<u8> {
        let enc = tlv(0x30, &[tlv(0x06, DATA), tlv(0xa0, &tlv(0x04, payload))].concat());
        // A misleading XML fragment in a certificate must never be selected.
        let signed = tlv(0x30, &[vec![0x02, 0x01, 0x01, 0x31, 0x00], enc,
            tlv(0xa0, b"<plist>wrong\x82</plist>"), vec![0x31, 0x00]].concat());
        tlv(0x30, &[tlv(0x06, SIGNED_DATA), tlv(0xa0, &signed)].concat())
    }

    #[test]
    fn extracts_only_encapsulated_content() {
        let payload = b"<plist><dict/></plist>";
        assert_eq!(content(&cms(payload)).unwrap(), payload);
        let long = vec![b'a'; 300];
        assert_eq!(content(&cms(&long)).unwrap(), long);
    }

    #[test]
    fn accepts_ber_length_encodings() {
        let der = cms(b"payload");
        assert!(der[1] < 128);
        let body = &der[2..];
        let mut long = vec![0x30, 0x83, 0, 0, body.len() as u8];
        long.extend(body);
        assert_eq!(content(&long).unwrap(), b"payload");
        let mut indefinite = vec![0x30, 0x80];
        indefinite.extend(body);
        indefinite.extend([0, 0]);
        assert_eq!(content(&indefinite).unwrap(), b"payload");
    }

    #[test]
    fn joins_constructed_octet_strings() {
        let chunks = [0x24, 0x80, 0x04, 0x02, b'a', b'b',
            0x24, 0x03, 0x04, 0x01, b'c', 0, 0];
        let mut input = chunks.as_slice();
        let mut output = Vec::new();
        octets(&mut input, &mut output, 0).unwrap();
        assert_eq!(output, b"abc");
        assert!(input.is_empty());
    }

    #[test]
    fn rejects_truncation_and_wrong_type() {
        let mut record = cms(b"test");
        for n in 0..record.len() { assert!(content(&record[..n]).is_err()); }
        let version = record.iter().position(|b| *b == 0x02).unwrap();
        record[version] = 0x03;
        assert!(content(&record).is_err());
        assert!(content(b"\x30\x80").is_err());
    }
}
