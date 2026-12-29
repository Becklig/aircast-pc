//! Fil de discussion AirCast PC.
//!
//! Toutes les valeurs entières sont encodées en big-endian.
//!
//! ```text
//! Client -> Serveur :  "AIRC" | version:u16 | code:u32                 (10 octets)
//! Serveur -> Client :  statut:u8 | longueur_nom:u16 | nom:utf8[...]
//! Serveur -> Client :  type:u8 (=1) | largeur:u32 | hauteur:u32
//!                      | sequence:u64 | longueur:u32 | jpeg[...]
//! ```
//!
//! Serveur -> Client :  type:u8 (=2) | sequence:u64 | longueur:u32
//!                      | pcm_s16le[...]              (version 3 uniquement)
//!
//! Trois versions du protocole coexistent :
//! - version 1 : diffusion continue, sans accusé de réception (AirCast PC 1.1) ;
//! - version 2 : le spectateur renvoie `sequence:u64` après avoir décodé chaque
//!   trame ; le partageur n'envoie la suivante qu'après cet accusé de réception
//!   et saute les images intermédiaires. Le réseau ne peut donc plus accumuler
//!   de retard quand le débit ou le décodage ralentit ;
//! - version 3 : identique à la version 2, avec en plus des paquets audio PCM
//!   48 kHz stéréo 16 bits entrelacés (20 ms par paquet) lorsque l'hôte active
//!   le partage de l'audio du système. Les anciens spectateurs ne reçoivent
//!   jamais de paquets audio : ils négocient la version 1 ou 2.
//!
//! Le serveur accepte les trois versions ; un spectateur récent tente la
//! version 3, puis se rabat sur la version 2 puis la version 1 s'il parle à un
//! partageur plus ancien.

use std::io::{self, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAGIC: [u8; 4] = *b"AIRC";
pub const PROTOCOL_VERSION: u16 = 1;
/// Version avec acquittement de chaque trame (pas d'accumulation de retard).
pub const PROTOCOL_VERSION_ACK: u16 = 2;
/// Version avec acquittement vidéo et paquets audio PCM.
pub const PROTOCOL_VERSION_AUDIO: u16 = 3;
pub const MAX_SUPPORTED_VERSION: u16 = PROTOCOL_VERSION_AUDIO;
/// Taille d'un accusé de réception : `sequence:u64` en big-endian.
pub const ACK_LEN: usize = 8;
pub const DEFAULT_PORT: u16 = 47800;
/// Nombre de ports successifs essayés si le port demandé est occupé.
pub const PORT_RANGE: u16 = 5;

pub const STATUS_OK: u8 = 0;
pub const STATUS_BAD_CODE: u8 = 1;

pub const FRAME_KIND: u8 = 1;
pub const FRAME_HEADER_LEN: usize = 21;
pub const AUDIO_KIND: u8 = 2;
/// `type:u8 (=2) | sequence:u64 | longueur:u32`
pub const AUDIO_HEADER_LEN: usize = 13;
pub const MAX_NAME_BYTES: usize = 96;
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_AUDIO_BYTES: usize = 64 * 1024;
pub const MAX_DIMENSION: u32 = 16_384;
/// Format audio imposé par le protocole v3.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_BITS_PER_SAMPLE: u16 = 16;
/// 20 ms de PCM : 960 trames × 2 canaux × 2 octets = 3840 octets.
pub const AUDIO_PACKET_FRAMES: usize = 960;
pub const AUDIO_PACKET_BYTES: usize = AUDIO_PACKET_FRAMES * AUDIO_CHANNELS as usize * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub payload_len: u32,
}

/// En-tête d'un paquet audio (sans le type de paquet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioHeader {
    pub seq: u64,
    pub payload_len: u32,
}

/// En-tête d'un paquet reçu sur le fil (vidéo ou audio).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketHeader {
    Video(FrameHeader),
    Audio(AudioHeader),
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[allow(dead_code)]
pub fn write_client_hello(writer: &mut impl Write, code: u32) -> io::Result<()> {
    write_client_hello_version(writer, PROTOCOL_VERSION, code)
}

/// Envoie le paquet d'accueil avec la version de protocole demandée.
pub fn write_client_hello_version(
    writer: &mut impl Write,
    version: u16,
    code: u32,
) -> io::Result<()> {
    let mut buf = [0u8; 10];
    buf[..4].copy_from_slice(&MAGIC);
    buf[4..6].copy_from_slice(&version.to_be_bytes());
    buf[6..10].copy_from_slice(&(code % 1_000_000).to_be_bytes());
    writer.write_all(&buf)?;
    writer.flush()
}

/// Lit le paquet d'accueil du client et renvoie `(version, code)`.
/// Les versions 1 (anciens spectateurs) et 2 sont acceptées.
pub fn read_client_hello(reader: &mut impl Read) -> io::Result<(u16, u32)> {
    let mut buf = [0u8; 10];
    reader.read_exact(&mut buf)?;
    if buf[..4] != MAGIC {
        return Err(invalid_data("paquet d'accueil invalide"));
    }
    let version = u16::from_be_bytes([buf[4], buf[5]]);
    if !(PROTOCOL_VERSION..=MAX_SUPPORTED_VERSION).contains(&version) {
        return Err(invalid_data("version du protocole non prise en charge"));
    }
    let code = u32::from_be_bytes([buf[6], buf[7], buf[8], buf[9]]);
    Ok((version, code))
}

/// Accusé de réception d'une trame (version 2) : numéro de séquence décodé.
pub fn write_ack(writer: &mut impl Write, seq: u64) -> io::Result<()> {
    writer.write_all(&seq.to_be_bytes())?;
    writer.flush()
}

#[allow(dead_code)]
pub fn read_ack(reader: &mut impl Read) -> io::Result<u64> {
    let mut buf = [0u8; ACK_LEN];
    reader.read_exact(&mut buf)?;
    Ok(u64::from_be_bytes(buf))
}

pub fn write_server_hello(
    writer: &mut impl Write,
    status: u8,
    server_name: &str,
) -> io::Result<()> {
    let bytes = server_name.as_bytes();
    let len = bytes.len().min(MAX_NAME_BYTES);
    let mut buf = Vec::with_capacity(3 + len);
    buf.push(status);
    buf.extend_from_slice(&(len as u16).to_be_bytes());
    buf.extend_from_slice(&bytes[..len]);
    writer.write_all(&buf)?;
    writer.flush()
}

/// Lit la réponse du serveur et renvoie `(statut, nom du serveur)`.
pub fn read_server_hello(reader: &mut impl Read) -> io::Result<(u8, String)> {
    let mut head = [0u8; 3];
    reader.read_exact(&mut head)?;
    let status = head[0];
    let len = u16::from_be_bytes([head[1], head[2]]) as usize;
    if len > MAX_NAME_BYTES {
        return Err(invalid_data("réponse du serveur invalide"));
    }
    let mut name = vec![0u8; len];
    reader.read_exact(&mut name)?;
    Ok((status, String::from_utf8_lossy(&name).into_owned()))
}

pub fn frame_header_bytes(header: &FrameHeader) -> [u8; FRAME_HEADER_LEN] {
    let mut buf = [0u8; FRAME_HEADER_LEN];
    buf[0] = FRAME_KIND;
    buf[1..5].copy_from_slice(&header.width.to_be_bytes());
    buf[5..9].copy_from_slice(&header.height.to_be_bytes());
    buf[9..17].copy_from_slice(&header.seq.to_be_bytes());
    buf[17..21].copy_from_slice(&header.payload_len.to_be_bytes());
    buf
}

pub fn validate_frame_header(header: &FrameHeader) -> io::Result<()> {
    if header.width == 0
        || header.height == 0
        || header.width > MAX_DIMENSION
        || header.height > MAX_DIMENSION
    {
        return Err(invalid_data("dimensions de trame invalides"));
    }
    if header.payload_len == 0 || header.payload_len as usize > MAX_FRAME_BYTES {
        return Err(invalid_data("taille de trame invalide"));
    }
    Ok(())
}

pub fn write_frame(writer: &mut impl Write, header: FrameHeader, payload: &[u8]) -> io::Result<()> {
    validate_frame_header(&header)?;
    if payload.len() != header.payload_len as usize {
        return Err(invalid_data("taille de charge utile incohérente"));
    }
    let head = frame_header_bytes(&header);
    writer.write_all(&head)?;
    writer.write_all(payload)?;
    writer.flush()
}

fn decode_frame_header(buf: &[u8; FRAME_HEADER_LEN - 1]) -> io::Result<FrameHeader> {
    // `buf` contient l'en-tête vidéo sans son octet de type.
    let header = FrameHeader {
        width: u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]),
        height: u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]),
        seq: u64::from_be_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
        payload_len: u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]),
    };
    validate_frame_header(&header)?;
    Ok(header)
}

#[cfg(test)]
pub fn read_frame_header(reader: &mut impl Read) -> io::Result<FrameHeader> {
    let mut buf = [0u8; FRAME_HEADER_LEN];
    reader.read_exact(&mut buf)?;
    if buf[0] != FRAME_KIND {
        return Err(invalid_data("type de trame inconnu"));
    }
    let mut body = [0u8; FRAME_HEADER_LEN - 1];
    body.copy_from_slice(&buf[1..]);
    decode_frame_header(&body)
}

pub fn read_frame_payload(reader: &mut impl Read, len: usize) -> io::Result<Vec<u8>> {
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(invalid_data("taille de trame invalide"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

pub fn validate_audio_header(header: &AudioHeader) -> io::Result<()> {
    if header.payload_len == 0 || header.payload_len as usize > MAX_AUDIO_BYTES {
        return Err(invalid_data("taille de paquet audio invalide"));
    }
    Ok(())
}

pub fn audio_header_bytes(header: &AudioHeader) -> [u8; AUDIO_HEADER_LEN] {
    let mut buf = [0u8; AUDIO_HEADER_LEN];
    buf[0] = AUDIO_KIND;
    buf[1..9].copy_from_slice(&header.seq.to_be_bytes());
    buf[9..13].copy_from_slice(&header.payload_len.to_be_bytes());
    buf
}

/// Envoie un paquet audio PCM (protocole v3).
pub fn write_audio_packet(writer: &mut impl Write, seq: u64, payload: &[u8]) -> io::Result<()> {
    let header = AudioHeader {
        seq,
        payload_len: payload.len() as u32,
    };
    validate_audio_header(&header)?;
    if payload.len() != header.payload_len as usize {
        return Err(invalid_data("taille de paquet audio incohérente"));
    }
    let head = audio_header_bytes(&header);
    writer.write_all(&head)?;
    writer.write_all(payload)?;
    writer.flush()
}

pub fn read_audio_payload(reader: &mut impl Read, len: usize) -> io::Result<Vec<u8>> {
    if len == 0 || len > MAX_AUDIO_BYTES {
        return Err(invalid_data("taille de paquet audio invalide"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

/// Lit le type de paquet puis l'en-tête correspondant (vidéo ou audio).
pub fn read_packet_header(reader: &mut impl Read) -> io::Result<PacketHeader> {
    let mut kind = [0u8; 1];
    reader.read_exact(&mut kind)?;
    match kind[0] {
        FRAME_KIND => {
            let mut body = [0u8; FRAME_HEADER_LEN - 1];
            reader.read_exact(&mut body)?;
            decode_frame_header(&body).map(PacketHeader::Video)
        }
        AUDIO_KIND => {
            let mut body = [0u8; AUDIO_HEADER_LEN - 1];
            reader.read_exact(&mut body)?;
            let header = AudioHeader {
                seq: u64::from_be_bytes([
                    body[0], body[1], body[2], body[3], body[4], body[5], body[6], body[7],
                ]),
                payload_len: u32::from_be_bytes([body[8], body[9], body[10], body[11]]),
            };
            validate_audio_header(&header)?;
            Ok(PacketHeader::Audio(header))
        }
        _ => Err(invalid_data("type de trame inconnu")),
    }
}

/// Code de sécurité à 6 chiffres (000000 à 999999).
pub fn random_code() -> u32 {
    let mut bytes = [0u8; 4];
    for _ in 0..8 {
        if getrandom::fill(&mut bytes).is_ok() {
            return u32::from_le_bytes(bytes) % 1_000_000;
        }
    }
    // Repli très improbable : horloge + PID.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    nanos.wrapping_add(std::process::id().wrapping_mul(2_654_435_761)) % 1_000_000
}

/// Formate un code sous la forme `123456`.
pub fn format_code(code: u32) -> String {
    format!("{:06}", code % 1_000_000)
}

/// Formate un code pour l'affichage : `123 456`.
pub fn display_code(code: u32) -> String {
    let s = format_code(code);
    format!("{} {}", &s[..3], &s[3..])
}

/// Analyse une saisie de code à 6 chiffres (les espaces sont ignorés).
pub fn parse_code(input: &str) -> Option<u32> {
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.len() != 6 || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    cleaned.parse::<u32>().ok()
}

/// Comparaison à temps constant (évite de fuiter le code par timing).
pub fn codes_equal(a: u32, b: u32) -> bool {
    let a = a.to_be_bytes();
    let b = b.to_be_bytes();
    let mut diff = 0u8;
    for i in 0..4 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn code_roundtrip_and_format() {
        for code in [0u32, 7, 42, 123_456, 999_999] {
            let formatted = format_code(code);
            assert_eq!(formatted.len(), 6);
            assert_eq!(parse_code(&formatted), Some(code));
        }
        assert_eq!(display_code(123_456), "123 456");
        assert_eq!(parse_code("123 456"), Some(123_456));
        assert_eq!(parse_code("12"), None);
        assert_eq!(parse_code("12a456"), None);
        assert_eq!(parse_code("1234567"), None);
    }

    #[test]
    fn random_code_is_in_range() {
        for _ in 0..200 {
            assert!(random_code() < 1_000_000);
        }
    }

    #[test]
    fn equality_is_correct() {
        assert!(codes_equal(123_456, 123_456));
        assert!(!codes_equal(123_456, 123_457));
        assert!(!codes_equal(0, 1 << 24));
    }

    #[test]
    fn client_hello_roundtrip() {
        let mut buf = Vec::new();
        write_client_hello(&mut buf, 654_321).unwrap();
        assert_eq!(buf.len(), 10);
        let mut cursor = Cursor::new(buf);
        let (version, code) = read_client_hello(&mut cursor).unwrap();
        assert_eq!(version, PROTOCOL_VERSION);
        assert_eq!(code, 654_321);
    }

    #[test]
    fn version_2_and_3_hello_are_accepted_and_unknown_versions_rejected() {
        for expected in [
            PROTOCOL_VERSION,
            PROTOCOL_VERSION_ACK,
            PROTOCOL_VERSION_AUDIO,
        ] {
            let mut buf = Vec::new();
            write_client_hello_version(&mut buf, expected, 42).unwrap();
            let mut cursor = Cursor::new(buf);
            let (version, code) = read_client_hello(&mut cursor).unwrap();
            assert_eq!(version, expected);
            assert_eq!(code, 42);
        }

        let mut buf = Vec::new();
        write_client_hello_version(&mut buf, 99, 42).unwrap();
        let mut cursor = Cursor::new(buf);
        assert!(read_client_hello(&mut cursor).is_err());
    }

    #[test]
    fn audio_packet_roundtrip_and_demux() {
        let pcm = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut buf = Vec::new();
        write_audio_packet(&mut buf, 42, &pcm).unwrap();
        assert_eq!(buf.len(), AUDIO_HEADER_LEN + pcm.len());
        let mut cursor = Cursor::new(buf);
        let header = read_packet_header(&mut cursor).unwrap();
        match header {
            PacketHeader::Audio(header) => {
                assert_eq!(header.seq, 42);
                assert_eq!(header.payload_len, pcm.len() as u32);
                let payload = read_audio_payload(&mut cursor, header.payload_len as usize).unwrap();
                assert_eq!(payload, pcm);
            }
            other => panic!("paquet audio attendu, obtenu {other:?}"),
        }

        // Un flux mixte vidéo + audio est correctement démultiplexé.
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xD9];
        let mut buf = Vec::new();
        write_frame(
            &mut buf,
            FrameHeader {
                width: 16,
                height: 8,
                seq: 7,
                payload_len: jpeg.len() as u32,
            },
            &jpeg,
        )
        .unwrap();
        write_audio_packet(&mut buf, 9, &pcm).unwrap();
        let mut cursor = Cursor::new(buf);
        let PacketHeader::Video(video) = read_packet_header(&mut cursor).unwrap() else {
            panic!("en-tête vidéo attendu");
        };
        assert_eq!((video.width, video.height, video.seq), (16, 8, 7));
        let read_jpeg = read_frame_payload(&mut cursor, video.payload_len as usize).unwrap();
        assert_eq!(read_jpeg, jpeg);
        let PacketHeader::Audio(audio) = read_packet_header(&mut cursor).unwrap() else {
            panic!("en-tête audio attendu");
        };
        assert_eq!((audio.seq, audio.payload_len), (9, pcm.len() as u32));
        let read_pcm = read_audio_payload(&mut cursor, audio.payload_len as usize).unwrap();
        assert_eq!(read_pcm, pcm);
    }

    #[test]
    fn invalid_audio_packet_is_rejected() {
        let mut buf = Vec::new();
        let header = AudioHeader {
            seq: 1,
            payload_len: 0,
        };
        assert!(write_audio_packet(&mut buf, header.seq, &[]).is_err());
        let mut buf = Vec::new();
        write_audio_packet(&mut buf, 1, &[0u8; MAX_AUDIO_BYTES + 1]).unwrap_err();
        let mut cursor = Cursor::new(vec![99u8, 0, 0]);
        assert!(read_packet_header(&mut cursor).is_err());
    }

    #[test]
    fn ack_roundtrip_and_truncated_ack() {
        let mut buf = Vec::new();
        write_ack(&mut buf, 0x0102_0304_0506_0708).unwrap();
        assert_eq!(buf.len(), ACK_LEN);
        let mut cursor = Cursor::new(buf);
        assert_eq!(read_ack(&mut cursor).unwrap(), 0x0102_0304_0506_0708);
        let mut cursor = Cursor::new(vec![0u8; 3]);
        assert!(read_ack(&mut cursor).is_err());
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut cursor = Cursor::new(vec![0u8; 10]);
        let err = read_client_hello(&mut cursor).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn server_hello_roundtrip() {
        let mut buf = Vec::new();
        let long_name = "é".repeat(200);
        write_server_hello(&mut buf, STATUS_OK, &long_name).unwrap();
        let mut cursor = Cursor::new(buf);
        let (status, name) = read_server_hello(&mut cursor).unwrap();
        assert_eq!(status, STATUS_OK);
        assert!(name.len() <= MAX_NAME_BYTES);
        assert_eq!(
            name,
            long_name
                .chars()
                .take(MAX_NAME_BYTES / 2)
                .collect::<String>()
        );
    }

    #[test]
    fn frame_roundtrip() {
        let payload = vec![7u8; 1024];
        let header = FrameHeader {
            width: 1280,
            height: 720,
            seq: 12_345,
            payload_len: payload.len() as u32,
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, header, &payload).unwrap();
        assert_eq!(buf.len(), FRAME_HEADER_LEN + payload.len());

        let mut cursor = Cursor::new(buf);
        let read_header = read_frame_header(&mut cursor).unwrap();
        assert_eq!(read_header, header);
        let read_payload =
            read_frame_payload(&mut cursor, read_header.payload_len as usize).unwrap();
        assert_eq!(read_payload, payload);
    }

    #[test]
    fn oversized_or_empty_frame_is_rejected() {
        let mut buf = Vec::new();
        let header = FrameHeader {
            width: 0,
            height: 10,
            seq: 1,
            payload_len: 10,
        };
        assert!(write_frame(&mut buf, header, &[0u8; 10]).is_err());

        let header = FrameHeader {
            width: 10,
            height: 10,
            seq: 1,
            payload_len: (MAX_FRAME_BYTES + 1) as u32,
        };
        assert!(write_frame(&mut buf, header, &[]).is_err());
    }

    #[test]
    fn truncated_stream_returns_error() {
        let mut cursor = Cursor::new(vec![FRAME_KIND, 0, 0]);
        assert!(read_frame_header(&mut cursor).is_err());
    }
}
