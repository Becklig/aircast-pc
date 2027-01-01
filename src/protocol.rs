//! Fil de discussion AirCast.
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
//! Cinq versions du protocole coexistent :
//! - version 1 : diffusion continue, sans accusé de réception (AirCast 1.1) ;
//! - version 2 : le spectateur renvoie `sequence:u64` après avoir décodé chaque
//!   trame ; le partageur n'envoie la suivante qu'après cet accusé de réception
//!   et saute les images intermédiaires. Le réseau ne peut donc plus accumuler
//!   de retard quand le débit ou le décodage ralentit ;
//! - version 3 : identique à la version 2, avec en plus des paquets audio PCM
//!   48 kHz stéréo 16 bits entrelacés (20 ms par paquet) lorsque l'hôte active
//!   le partage de l'audio du système. Les anciens spectateurs ne reçoivent
//!   jamais de paquets audio : ils négocient la version 1 ou 2 ;
//! - version 4 : identique à la version 3, avec en plus l'authentification par
//!   code ou par jeton mémorisé. L'hôte renvoie alors son identifiant stable et
//!   un jeton d'appareil après une connexion réussie par code.
//! - version 5 : identique à la version 4, avec en plus le contrôle à distance
//!   (souris et clavier) lorsque l'hôte l'autorise. Les messages du spectateur
//!   sont typés : accusé de réception encadré ou événement de contrôle. L'hôte
//!   annonce sa capacité dans la réponse d'accueil puis envoie son état de
//!   contrôle.
//!
//! Le serveur accepte les cinq versions ; un spectateur récent tente la
//! version 5, puis se rabat sur la version 4, la version 3, la version 2 puis
//! la version 1 s'il parle à un partageur plus ancien.

use crate::control::{ControlEvent, ControlKey, MouseButton};
use std::io::{self, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAGIC: [u8; 4] = *b"AIRC";
pub const PROTOCOL_VERSION: u16 = 1;
/// Version avec acquittement de chaque trame (pas d'accumulation de retard).
pub const PROTOCOL_VERSION_ACK: u16 = 2;
/// Version avec acquittement vidéo et paquets audio PCM.
pub const PROTOCOL_VERSION_AUDIO: u16 = 3;
/// Version avec authentification par jeton d'appareil mémorisé.
pub const PROTOCOL_VERSION_TRUST: u16 = 4;
/// Version avec contrôle à distance souris/clavier.
pub const PROTOCOL_VERSION_CONTROL: u16 = 5;
pub const MAX_SUPPORTED_VERSION: u16 = PROTOCOL_VERSION_CONTROL;
/// Taille d'un accusé de réception v1-v4 : `sequence:u64` en big-endian.
pub const ACK_LEN: usize = 8;
/// Accusé de réception v5 : `type:u8 (=1) | sequence:u64`.
pub const ACK_V5_LEN: usize = 9;
pub const DEFAULT_PORT: u16 = 47800;
/// Nombre de ports successifs essayés si le port demandé est occupé.
pub const PORT_RANGE: u16 = 5;

pub const STATUS_OK: u8 = 0;
pub const STATUS_BAD_CODE: u8 = 1;
/// Jeton d'appareil inconnu ou révoqué (protocole v4).
pub const STATUS_BAD_TOKEN: u8 = 2;

pub const AUTH_MODE_CODE: u8 = 0;
pub const AUTH_MODE_TOKEN: u8 = 1;
pub const MAX_TOKEN_BYTES: usize = 128;
pub const MAX_HOST_ID_BYTES: usize = 64;

pub const FRAME_KIND: u8 = 1;
pub const FRAME_HEADER_LEN: usize = 21;
pub const AUDIO_KIND: u8 = 2;
/// `type:u8 (=2) | sequence:u64 | longueur:u32`
pub const AUDIO_HEADER_LEN: usize = 13;
/// État du contrôle à distance envoyé par l'hôte (protocole v5).
pub const CONTROL_STATE_KIND: u8 = 3;
/// `type:u8 (=3) | drapeaux:u8`
#[cfg_attr(not(test), allow(dead_code))]
pub const CONTROL_STATE_HEADER_LEN: usize = 2;
pub const CONTROL_STATE_ALLOWED: u8 = 1;
pub const CONTROL_STATE_ACTIVE: u8 = 2;
/// Capacité annoncée dans la réponse d'accueil v5 : bit 0 = contrôle autorisé.
pub const CONTROL_CAPABILITY_ALLOWED: u8 = 1;

/// Messages envoyés par le spectateur en protocole v5.
pub const CLIENT_ACK_KIND: u8 = 1;
pub const CLIENT_CONTROL_KIND: u8 = 2;
pub const CONTROL_POINTER_MOVE: u8 = 1;
pub const CONTROL_MOUSE_BUTTON: u8 = 2;
pub const CONTROL_WHEEL: u8 = 3;
pub const CONTROL_KEY: u8 = 4;
/// Taille maximale d'un message client v5 (accusé encadré : 9 octets).
pub const CLIENT_MESSAGE_MAX_LEN: usize = ACK_V5_LEN;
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

/// État du contrôle à distance annoncé par l'hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlState {
    pub allowed: bool,
    pub active: bool,
}

/// En-tête d'un paquet reçu sur le fil (vidéo, audio ou état du contrôle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketHeader {
    Video(FrameHeader),
    Audio(AudioHeader),
    ControlState(ControlState),
}

/// Réponse complète de l'hôte en protocole v5.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHelloV5 {
    pub status: u8,
    pub server_name: String,
    pub host_id: String,
    pub token: String,
    pub control_allowed: bool,
}

/// Message envoyé par le spectateur en protocole v5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientMessage {
    Ack(u64),
    Control(ControlEvent),
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        let next = index + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    &text[..end]
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn random_fill(out: &mut [u8]) {
    if getrandom::fill(out).is_ok() {
        return;
    }
    // Repli très improbable : générateur pseudo-aléatoire semé par l'horloge
    // et le PID, suffisant pour ne pas bloquer la création d'un jeton.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut seed = nanos ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for chunk in out.chunks_mut(8) {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let bytes = z.to_le_bytes();
        for (dst, src) in chunk.iter_mut().zip(bytes.iter()) {
            *dst = *src;
        }
    }
}

/// Jeton d'appareil aléatoire (256 bits, encodé en hexadécimal).
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    random_fill(&mut bytes);
    hex_encode(&bytes)
}

/// Identifiant aléatoire d'hôte (128 bits, encodé en hexadécimal).
pub fn random_host_id() -> String {
    let mut bytes = [0u8; 16];
    random_fill(&mut bytes);
    hex_encode(&bytes)
}

/// Paquet d'accueil complet reçu par l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub version: u16,
    pub code: u32,
    /// Jeton d'appareil présenté (protocole v4 uniquement).
    pub token: Option<String>,
    /// Nom de l'appareil spectateur (protocole v4 uniquement).
    pub client_name: String,
}

/// Réponse complète de l'hôte en protocole v4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHelloV4 {
    pub status: u8,
    pub server_name: String,
    pub host_id: String,
    pub token: String,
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

/// Envoie le paquet d'accueil v4 avec une authentification par code.
pub fn write_client_hello_code_v4(
    writer: &mut impl Write,
    code: u32,
    client_name: &str,
) -> io::Result<()> {
    write_client_hello_trust(
        writer,
        PROTOCOL_VERSION_TRUST,
        AUTH_MODE_CODE,
        code,
        "",
        client_name,
    )
}

/// Envoie le paquet d'accueil v4 avec un jeton d'appareil mémorisé.
pub fn write_client_hello_token_v4(
    writer: &mut impl Write,
    token: &str,
    client_name: &str,
) -> io::Result<()> {
    write_client_hello_trust(
        writer,
        PROTOCOL_VERSION_TRUST,
        AUTH_MODE_TOKEN,
        0,
        token,
        client_name,
    )
}

/// Envoie le paquet d'accueil v5 avec une authentification par code.
pub fn write_client_hello_code_v5(
    writer: &mut impl Write,
    code: u32,
    client_name: &str,
) -> io::Result<()> {
    write_client_hello_trust(
        writer,
        PROTOCOL_VERSION_CONTROL,
        AUTH_MODE_CODE,
        code,
        "",
        client_name,
    )
}

/// Envoie le paquet d'accueil v5 avec un jeton d'appareil mémorisé.
pub fn write_client_hello_token_v5(
    writer: &mut impl Write,
    token: &str,
    client_name: &str,
) -> io::Result<()> {
    write_client_hello_trust(
        writer,
        PROTOCOL_VERSION_CONTROL,
        AUTH_MODE_TOKEN,
        0,
        token,
        client_name,
    )
}

fn write_client_hello_trust(
    writer: &mut impl Write,
    version: u16,
    mode: u8,
    code: u32,
    token: &str,
    client_name: &str,
) -> io::Result<()> {
    let token = if mode == AUTH_MODE_TOKEN { token } else { "" };
    if token.len() > MAX_TOKEN_BYTES {
        return Err(invalid_data("jeton d'appareil trop long"));
    }
    let name = truncate_utf8(client_name.trim(), MAX_NAME_BYTES);
    let mut buf = Vec::with_capacity(15 + token.len() + name.len());
    buf.extend_from_slice(&MAGIC);
    buf.extend_from_slice(&version.to_be_bytes());
    buf.push(mode);
    buf.extend_from_slice(&(code % 1_000_000).to_be_bytes());
    buf.extend_from_slice(&(token.len() as u16).to_be_bytes());
    buf.extend_from_slice(token.as_bytes());
    buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
    buf.extend_from_slice(name.as_bytes());
    writer.write_all(&buf)?;
    writer.flush()
}

/// Lit le paquet d'accueil du client (versions 1 à 5).
pub fn read_client_hello_info(reader: &mut impl Read) -> io::Result<ClientHello> {
    let mut head = [0u8; 6];
    reader.read_exact(&mut head)?;
    if head[..4] != MAGIC {
        return Err(invalid_data("paquet d'accueil invalide"));
    }
    let version = u16::from_be_bytes([head[4], head[5]]);
    if !(PROTOCOL_VERSION..=MAX_SUPPORTED_VERSION).contains(&version) {
        return Err(invalid_data("version du protocole non prise en charge"));
    }
    if version < PROTOCOL_VERSION_TRUST {
        let mut code_buf = [0u8; 4];
        reader.read_exact(&mut code_buf)?;
        return Ok(ClientHello {
            version,
            code: u32::from_be_bytes(code_buf),
            token: None,
            client_name: String::new(),
        });
    }
    let mut rest = [0u8; 7];
    reader.read_exact(&mut rest)?;
    let mode = rest[0];
    let code = u32::from_be_bytes([rest[1], rest[2], rest[3], rest[4]]);
    let token_len = u16::from_be_bytes([rest[5], rest[6]]) as usize;
    if token_len > MAX_TOKEN_BYTES {
        return Err(invalid_data("jeton d'appareil trop long"));
    }
    let mut token_bytes = vec![0u8; token_len];
    if token_len > 0 {
        reader.read_exact(&mut token_bytes)?;
    }
    let mut name_len_buf = [0u8; 2];
    reader.read_exact(&mut name_len_buf)?;
    let name_len = u16::from_be_bytes(name_len_buf) as usize;
    if name_len > MAX_NAME_BYTES {
        return Err(invalid_data("nom d'appareil trop long"));
    }
    let mut name_bytes = vec![0u8; name_len];
    if name_len > 0 {
        reader.read_exact(&mut name_bytes)?;
    }
    let client_name = String::from_utf8_lossy(&name_bytes).into_owned();
    let token = match mode {
        AUTH_MODE_CODE => {
            if token_len != 0 {
                return Err(invalid_data("jeton inattendu en mode code"));
            }
            None
        }
        AUTH_MODE_TOKEN => {
            if token_len == 0 {
                return Err(invalid_data("jeton d'appareil manquant"));
            }
            let token = String::from_utf8(token_bytes)
                .map_err(|_| invalid_data("jeton d'appareil invalide"))?;
            if !token.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(invalid_data("jeton d'appareil invalide"));
            }
            Some(token)
        }
        _ => return Err(invalid_data("mode d'authentification inconnu")),
    };
    Ok(ClientHello {
        version,
        code,
        token,
        client_name,
    })
}

/// Lit le paquet d'accueil du client et renvoie `(version, code)`.
/// Les versions 1 à 5 sont acceptées.
#[cfg_attr(not(test), allow(dead_code))]
pub fn read_client_hello(reader: &mut impl Read) -> io::Result<(u16, u32)> {
    let hello = read_client_hello_info(reader)?;
    Ok((hello.version, hello.code))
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

/// Accusé de réception v5 encadré par son type.
pub fn write_ack_v5(writer: &mut impl Write, seq: u64) -> io::Result<()> {
    let mut buf = [0u8; ACK_V5_LEN];
    buf[0] = CLIENT_ACK_KIND;
    buf[1..].copy_from_slice(&seq.to_be_bytes());
    writer.write_all(&buf)?;
    writer.flush()
}

fn encode_control_payload(event: ControlEvent, out: &mut [u8; CLIENT_MESSAGE_MAX_LEN]) -> usize {
    out[0] = CLIENT_CONTROL_KIND;
    match event {
        ControlEvent::PointerMove { x, y } => {
            out[1] = CONTROL_POINTER_MOVE;
            out[2..4].copy_from_slice(&x.to_be_bytes());
            out[4..6].copy_from_slice(&y.to_be_bytes());
            6
        }
        ControlEvent::MouseButton { button, pressed } => {
            out[1] = CONTROL_MOUSE_BUTTON;
            out[2] = button.code();
            out[3] = u8::from(pressed);
            4
        }
        ControlEvent::Wheel { dx, dy } => {
            out[1] = CONTROL_WHEEL;
            out[2..4].copy_from_slice(&dx.to_be_bytes());
            out[4..6].copy_from_slice(&dy.to_be_bytes());
            6
        }
        ControlEvent::Key { key, pressed } => {
            out[1] = CONTROL_KEY;
            out[2..4].copy_from_slice(&key.code().to_be_bytes());
            out[4] = u8::from(pressed);
            5
        }
    }
}

/// Envoie un événement de contrôle au format encadré du protocole v5.
pub fn write_control_event(writer: &mut impl Write, event: ControlEvent) -> io::Result<()> {
    let mut buf = [0u8; CLIENT_MESSAGE_MAX_LEN];
    let len = encode_control_payload(event, &mut buf);
    writer.write_all(&buf[..len])?;
    writer.flush()
}

fn parse_bool_byte(value: u8) -> io::Result<bool> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid_data("état booléen invalide")),
    }
}

fn decode_control_event(buf: &[u8]) -> io::Result<Option<(ControlEvent, usize)>> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let tag = buf[1];
    let needed = match tag {
        CONTROL_POINTER_MOVE | CONTROL_WHEEL => 6,
        CONTROL_MOUSE_BUTTON => 4,
        CONTROL_KEY => 5,
        _ => return Err(invalid_data("événement de contrôle inconnu")),
    };
    if buf.len() < needed {
        return Ok(None);
    }
    let event = match tag {
        CONTROL_POINTER_MOVE => ControlEvent::PointerMove {
            x: u16::from_be_bytes([buf[2], buf[3]]),
            y: u16::from_be_bytes([buf[4], buf[5]]),
        },
        CONTROL_MOUSE_BUTTON => ControlEvent::MouseButton {
            button: MouseButton::from_code(buf[2])
                .ok_or_else(|| invalid_data("bouton de souris inconnu"))?,
            pressed: parse_bool_byte(buf[3])?,
        },
        CONTROL_WHEEL => ControlEvent::Wheel {
            dx: i16::from_be_bytes([buf[2], buf[3]]),
            dy: i16::from_be_bytes([buf[4], buf[5]]),
        },
        CONTROL_KEY => ControlEvent::Key {
            key: ControlKey::from_code(u16::from_be_bytes([buf[2], buf[3]]))
                .ok_or_else(|| invalid_data("touche inconnue"))?,
            pressed: parse_bool_byte(buf[4])?,
        },
        _ => unreachable!(),
    };
    Ok(Some((event, needed)))
}

/// Décode un message client v5 depuis un tampon potentiellement partiel.
/// Renvoie `None` s'il faut attendre davantage d'octets.
pub fn decode_client_message(buf: &[u8]) -> io::Result<Option<(ClientMessage, usize)>> {
    if buf.is_empty() {
        return Ok(None);
    }
    match buf[0] {
        CLIENT_ACK_KIND => {
            if buf.len() < ACK_V5_LEN {
                return Ok(None);
            }
            let seq = u64::from_be_bytes([
                buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8],
            ]);
            Ok(Some((ClientMessage::Ack(seq), ACK_V5_LEN)))
        }
        CLIENT_CONTROL_KIND => match decode_control_event(buf)? {
            Some((event, len)) => Ok(Some((ClientMessage::Control(event), len))),
            None => Ok(None),
        },
        _ => Err(invalid_data("type de message client inconnu")),
    }
}

/// Lit un message client v5 complet depuis un flux bloquant.
#[allow(dead_code)]
pub fn read_client_message(reader: &mut impl Read) -> io::Result<ClientMessage> {
    let mut kind = [0u8; 1];
    reader.read_exact(&mut kind)?;
    match kind[0] {
        CLIENT_ACK_KIND => {
            let mut seq = [0u8; 8];
            reader.read_exact(&mut seq)?;
            Ok(ClientMessage::Ack(u64::from_be_bytes(seq)))
        }
        CLIENT_CONTROL_KIND => {
            let mut tag = [0u8; 1];
            reader.read_exact(&mut tag)?;
            let mut buf = [0u8; CLIENT_MESSAGE_MAX_LEN];
            buf[0] = CLIENT_CONTROL_KIND;
            buf[1] = tag[0];
            let payload_len = match tag[0] {
                CONTROL_POINTER_MOVE | CONTROL_WHEEL => 4,
                CONTROL_MOUSE_BUTTON => 2,
                CONTROL_KEY => 3,
                _ => return Err(invalid_data("événement de contrôle inconnu")),
            };
            reader.read_exact(&mut buf[2..2 + payload_len])?;
            match decode_control_event(&buf[..2 + payload_len])? {
                Some((event, _)) => Ok(ClientMessage::Control(event)),
                None => Err(invalid_data("événement de contrôle tronqué")),
            }
        }
        _ => Err(invalid_data("type de message client inconnu")),
    }
}

pub fn write_server_hello(
    writer: &mut impl Write,
    status: u8,
    server_name: &str,
) -> io::Result<()> {
    let name = truncate_utf8(server_name, MAX_NAME_BYTES);
    let mut buf = Vec::with_capacity(3 + name.len());
    buf.push(status);
    buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
    buf.extend_from_slice(name.as_bytes());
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

fn server_hello_trust_bytes(
    status: u8,
    server_name: &str,
    host_id: &str,
    token: &str,
) -> io::Result<Vec<u8>> {
    if host_id.len() > MAX_HOST_ID_BYTES || token.len() > MAX_TOKEN_BYTES {
        return Err(invalid_data("réponse du serveur trop longue"));
    }
    let name = truncate_utf8(server_name, MAX_NAME_BYTES);
    let mut buf = Vec::with_capacity(1 + 2 + name.len() + 2 + host_id.len() + 2 + token.len() + 1);
    buf.push(status);
    buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
    buf.extend_from_slice(name.as_bytes());
    buf.extend_from_slice(&(host_id.len() as u16).to_be_bytes());
    buf.extend_from_slice(host_id.as_bytes());
    buf.extend_from_slice(&(token.len() as u16).to_be_bytes());
    buf.extend_from_slice(token.as_bytes());
    Ok(buf)
}

/// Réponse v4 de l'hôte : statut, nom, identifiant d'hôte et jeton éventuel.
pub fn write_server_hello_v4(
    writer: &mut impl Write,
    status: u8,
    server_name: &str,
    host_id: &str,
    token: &str,
) -> io::Result<()> {
    let buf = server_hello_trust_bytes(status, server_name, host_id, token)?;
    writer.write_all(&buf)?;
    writer.flush()
}

/// Réponse v5 de l'hôte : comme la v4, suivie des capacités annoncées.
pub fn write_server_hello_v5(
    writer: &mut impl Write,
    status: u8,
    server_name: &str,
    host_id: &str,
    token: &str,
    control_allowed: bool,
) -> io::Result<()> {
    let mut buf = server_hello_trust_bytes(status, server_name, host_id, token)?;
    buf.push(if control_allowed {
        CONTROL_CAPABILITY_ALLOWED
    } else {
        0
    });
    writer.write_all(&buf)?;
    writer.flush()
}

fn read_len_string(
    reader: &mut impl Read,
    max_len: usize,
    message: &'static str,
) -> io::Result<String> {
    let mut len_buf = [0u8; 2];
    reader.read_exact(&mut len_buf)?;
    let len = u16::from_be_bytes(len_buf) as usize;
    if len > max_len {
        return Err(invalid_data(message));
    }
    let mut bytes = vec![0u8; len];
    reader.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| invalid_data(message))
}

fn read_server_hello_trust_parts(
    reader: &mut impl Read,
) -> io::Result<(u8, String, String, String)> {
    let mut status = [0u8; 1];
    reader.read_exact(&mut status)?;
    let server_name = read_len_string(reader, MAX_NAME_BYTES, "réponse du serveur invalide")?;
    let host_id = read_len_string(reader, MAX_HOST_ID_BYTES, "réponse du serveur invalide")?;
    let token = read_len_string(reader, MAX_TOKEN_BYTES, "réponse du serveur invalide")?;
    Ok((status[0], server_name, host_id, token))
}

/// Lit la réponse v4 de l'hôte.
pub fn read_server_hello_v4(reader: &mut impl Read) -> io::Result<ServerHelloV4> {
    let (status, server_name, host_id, token) = read_server_hello_trust_parts(reader)?;
    Ok(ServerHelloV4 {
        status,
        server_name,
        host_id,
        token,
    })
}

/// Lit la réponse v5 de l'hôte.
pub fn read_server_hello_v5(reader: &mut impl Read) -> io::Result<ServerHelloV5> {
    let (status, server_name, host_id, token) = read_server_hello_trust_parts(reader)?;
    let mut caps = [0u8; 1];
    reader.read_exact(&mut caps)?;
    if caps[0] & !CONTROL_CAPABILITY_ALLOWED != 0 {
        return Err(invalid_data("capacités du serveur invalides"));
    }
    Ok(ServerHelloV5 {
        status,
        server_name,
        host_id,
        token,
        control_allowed: caps[0] & CONTROL_CAPABILITY_ALLOWED != 0,
    })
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

/// Envoie l'état du contrôle à distance au spectateur v5.
pub fn write_control_state(writer: &mut impl Write, state: ControlState) -> io::Result<()> {
    let mut flags = 0u8;
    if state.allowed {
        flags |= CONTROL_STATE_ALLOWED;
    }
    if state.active {
        flags |= CONTROL_STATE_ACTIVE;
    }
    writer.write_all(&[CONTROL_STATE_KIND, flags])?;
    writer.flush()
}

/// Lit le type de paquet puis l'en-tête correspondant (vidéo, audio ou état
/// du contrôle à distance).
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
        CONTROL_STATE_KIND => {
            let mut flags = [0u8; 1];
            reader.read_exact(&mut flags)?;
            if flags[0] & !(CONTROL_STATE_ALLOWED | CONTROL_STATE_ACTIVE) != 0 {
                return Err(invalid_data("état de contrôle invalide"));
            }
            Ok(PacketHeader::ControlState(ControlState {
                allowed: flags[0] & CONTROL_STATE_ALLOWED != 0,
                active: flags[0] & CONTROL_STATE_ACTIVE != 0,
            }))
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

/// Comparaison à temps constant de deux jetons d'appareil.
pub fn tokens_equal(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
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
        write_client_hello_code_v4(&mut buf, 42, "Poste test").unwrap();
        let mut cursor = Cursor::new(buf);
        let hello = read_client_hello_info(&mut cursor).unwrap();
        assert_eq!(hello.version, PROTOCOL_VERSION_TRUST);
        assert_eq!(hello.code, 42);
        assert_eq!(hello.token, None);
        assert_eq!(hello.client_name, "Poste test");

        let mut buf = Vec::new();
        write_client_hello_token_v4(&mut buf, "jeton-secret", "Poste test").unwrap();
        let mut cursor = Cursor::new(buf);
        let hello = read_client_hello_info(&mut cursor).unwrap();
        assert_eq!(hello.version, PROTOCOL_VERSION_TRUST);
        assert_eq!(hello.token.as_deref(), Some("jeton-secret"));

        let mut buf = Vec::new();
        write_client_hello_version(&mut buf, 99, 42).unwrap();
        let mut cursor = Cursor::new(buf);
        assert!(read_client_hello(&mut cursor).is_err());
    }

    #[test]
    fn v4_server_hello_roundtrip() {
        let mut buf = Vec::new();
        write_server_hello_v4(&mut buf, STATUS_OK, "PC Salon", "host-1", "token-1").unwrap();
        let mut cursor = Cursor::new(buf);
        let hello = read_server_hello_v4(&mut cursor).unwrap();
        assert_eq!(hello.status, STATUS_OK);
        assert_eq!(hello.server_name, "PC Salon");
        assert_eq!(hello.host_id, "host-1");
        assert_eq!(hello.token, "token-1");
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

    #[test]
    fn v5_hello_and_server_hello_roundtrip() {
        let mut buf = Vec::new();
        write_client_hello_code_v5(&mut buf, 123_456, "Poste v5").unwrap();
        let mut cursor = Cursor::new(buf);
        let hello = read_client_hello_info(&mut cursor).unwrap();
        assert_eq!(hello.version, PROTOCOL_VERSION_CONTROL);
        assert_eq!(hello.code, 123_456);
        assert_eq!(hello.client_name, "Poste v5");
        assert_eq!(hello.token, None);

        let mut buf = Vec::new();
        write_client_hello_token_v5(&mut buf, "jeton-v5", "Poste v5").unwrap();
        let mut cursor = Cursor::new(buf);
        let hello = read_client_hello_info(&mut cursor).unwrap();
        assert_eq!(hello.version, PROTOCOL_VERSION_CONTROL);
        assert_eq!(hello.token.as_deref(), Some("jeton-v5"));

        let mut buf = Vec::new();
        write_server_hello_v5(&mut buf, STATUS_OK, "PC Salon", "host-1", "token-1", true).unwrap();
        let mut cursor = Cursor::new(buf);
        let reply = read_server_hello_v5(&mut cursor).unwrap();
        assert_eq!(reply.status, STATUS_OK);
        assert_eq!(reply.server_name, "PC Salon");
        assert_eq!(reply.host_id, "host-1");
        assert_eq!(reply.token, "token-1");
        assert!(reply.control_allowed);

        let mut buf = Vec::new();
        write_server_hello_v5(&mut buf, STATUS_OK, "PC Salon", "host-1", "", false).unwrap();
        let mut cursor = Cursor::new(buf);
        assert!(!read_server_hello_v5(&mut cursor).unwrap().control_allowed);

        // Une capacité inconnue est refusée.
        let mut cursor = Cursor::new(vec![STATUS_OK, 0, 0, 0, 0, 0, 0, 2]);
        assert!(read_server_hello_v5(&mut cursor).is_err());
    }

    #[test]
    fn control_state_packet_roundtrip_and_validation() {
        let mut buf = Vec::new();
        write_control_state(
            &mut buf,
            ControlState {
                allowed: true,
                active: false,
            },
        )
        .unwrap();
        assert_eq!(buf.len(), CONTROL_STATE_HEADER_LEN);
        let mut cursor = Cursor::new(buf);
        assert_eq!(
            read_packet_header(&mut cursor).unwrap(),
            PacketHeader::ControlState(ControlState {
                allowed: true,
                active: false,
            })
        );

        let mut cursor = Cursor::new(vec![CONTROL_STATE_KIND, 0x80]);
        assert!(read_packet_header(&mut cursor).is_err());
    }

    #[test]
    fn v5_client_messages_roundtrip() {
        let events = [
            ControlEvent::PointerMove { x: 1234, y: 65_535 },
            ControlEvent::MouseButton {
                button: MouseButton::Right,
                pressed: true,
            },
            ControlEvent::Wheel { dx: -120, dy: 240 },
            ControlEvent::Key {
                key: ControlKey::ControlLeft,
                pressed: true,
            },
            ControlEvent::Key {
                key: ControlKey::F12,
                pressed: false,
            },
        ];
        for event in events {
            let mut buf = Vec::new();
            write_control_event(&mut buf, event).unwrap();
            assert!(buf.len() <= CLIENT_MESSAGE_MAX_LEN);
            let mut cursor = Cursor::new(buf.clone());
            assert_eq!(
                read_client_message(&mut cursor).unwrap(),
                ClientMessage::Control(event)
            );
            let (decoded, len) = decode_client_message(&buf).unwrap().unwrap();
            assert_eq!((decoded, len), (ClientMessage::Control(event), buf.len()));
        }
        let mut buf = Vec::new();
        write_ack_v5(&mut buf, 0x0102_0304_0506_0708).unwrap();
        assert_eq!(buf.len(), ACK_V5_LEN);
        let mut cursor = Cursor::new(buf.clone());
        assert_eq!(
            read_client_message(&mut cursor).unwrap(),
            ClientMessage::Ack(0x0102_0304_0506_0708)
        );
        assert_eq!(
            decode_client_message(&buf).unwrap(),
            Some((ClientMessage::Ack(0x0102_0304_0506_0708), ACK_V5_LEN))
        );
    }

    #[test]
    fn v5_partial_and_invalid_messages_are_handled() {
        let mut buf = Vec::new();
        write_control_event(&mut buf, ControlEvent::PointerMove { x: 1, y: 2 }).unwrap();
        for prefix_len in 0..buf.len() {
            assert!(decode_client_message(&buf[..prefix_len]).unwrap().is_none());
        }
        assert!(decode_client_message(&[99]).is_err());
        assert!(decode_client_message(&[CLIENT_CONTROL_KIND, 99]).is_err());
        // Bouton inconnu.
        assert!(decode_client_message(&[CLIENT_CONTROL_KIND, CONTROL_MOUSE_BUTTON, 9, 1]).is_err());
        // Octet booléen invalide.
        assert!(decode_client_message(&[CLIENT_CONTROL_KIND, CONTROL_MOUSE_BUTTON, 1, 2]).is_err());
        // Touche inconnue.
        assert!(decode_client_message(&[CLIENT_CONTROL_KIND, CONTROL_KEY, 0xFF, 0xFF, 1]).is_err());
        let mut cursor = Cursor::new(vec![CLIENT_CONTROL_KIND, CONTROL_POINTER_MOVE, 1]);
        assert!(read_client_message(&mut cursor).is_err());
    }
}
