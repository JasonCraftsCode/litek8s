//! The stock Go device plugin dials a Unix socket by filesystem path. It
//! also uses that percent-escaped path as its HTTP/2 authority. The client
//! can see a different mount path from the agent.


use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use h2::Codec;
use h2::frame::{BytesStr, DEFAULT_MAX_FRAME_SIZE, Frame, HEADER_LEN};
use hyper::Method;
use hyper::body::Bytes;
use std::future::poll_fn;
use std::io::Cursor;
use tokio::io::{self, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::net::UnixStream;

const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const HEADERS: u8 = 1;
const CONTINUATION: u8 = 9;
const END_HEADERS: u8 = 4;
const MAX_HEADER_BLOCK: usize = 32 * 1024;

fn socket_authority(mut authority: &[u8], socket: &str) -> bool {
    if !authority
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"%2f"))
    {
        return false;
    }
    let mut path = Vec::with_capacity(authority.len());
    while !authority.is_empty() {
        let (byte, rest) = match authority {
            [b'%', high, low, rest @ ..] => {
                let mut byte = [0];
                if hex::decode_to_slice([*high, *low], &mut byte).is_err() {
                    return false;
                }
                (byte[0], rest)
            }
            [byte, rest @ ..]
                if byte.is_ascii_alphanumeric() || b"-_.~!$&'()*+,;=:[]@".contains(byte) =>
            {
                (*byte, rest)
            }
            _ => return false,
        };
        if byte.is_ascii_control() {
            return false;
        }
        path.push(byte);
        authority = rest;
    }
    path.strip_suffix(socket.as_bytes())
        .is_some_and(|parent| parent.ends_with(b"/"))
}

// The registration listener checks local peer credentials before using this
// bridge. The authority is never used to locate a socket on the agent.
pub(in crate::kube::agent) async fn bridge(
    stream: UnixStream,
    server: DuplexStream,
    socket: &str,
    methods: &[&str],
) -> Result<()> {
    let (requests, mut responses) = stream.into_split();
    let (mut from_server, to_server) = io::split(server);
    tokio::try_join!(
        forward_requests(requests, to_server, socket, methods),
        async {
            io::copy(&mut from_server, &mut responses).await?;
            responses.shutdown().await?;
            Ok(())
        },
    )?;
    Ok(())
}

async fn forward_requests(
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    socket: &str,
    methods: &[&str],
) -> Result<()> {
    let mut preface = [0; PREFACE.len()];
    reader.read_exact(&mut preface).await?;
    ensure!(&preface == PREFACE, "invalid device plugin HTTP/2 preface");
    writer.write_all(&preface).await?;

    // Keep one HPACK decoder per connection. The outgoing encoder's table
    // is independent of the incoming one. Non-header frames pass through
    // byte for byte, including padding used by flow control.
    let mut codec = Codec::<_, Bytes>::new(io::join(Cursor::new(Vec::new()), writer));
    codec.set_max_recv_header_list_size(MAX_HEADER_BLOCK);
    let mut raw = Vec::new();
    while let Some([kind, flags]) = append_frame(&mut reader, &mut raw).await? {
        if kind == HEADERS {
            let mut end = flags & END_HEADERS != 0;
            while !end {
                let [kind, flags] = append_frame(&mut reader, &mut raw)
                    .await?
                    .context("incomplete device plugin HTTP/2 headers")?;
                ensure!(kind == CONTINUATION, "expected HTTP/2 continuation");
                end = flags & END_HEADERS != 0;
            }
            *codec.get_mut().reader_mut() = Cursor::new(std::mem::take(&mut raw));
            let frame = codec
                .next()
                .await
                .context("missing HTTP/2 headers")?
                .map_err(|error| anyhow::anyhow!("decode HTTP/2 headers: {error:?}"))?;
            let Frame::Headers(headers) = frame else {
                anyhow::bail!("expected HTTP/2 headers");
            };
            ensure!(
                !headers.is_over_size(),
                "oversized device plugin HTTP/2 headers"
            );
            let stream = headers.stream_id();
            let end_stream = headers.is_end_stream();
            let (mut pseudo, fields) = headers.into_parts();
            if pseudo.method == Some(Method::POST)
                && pseudo
                    .path
                    .as_ref()
                    .is_some_and(|path| methods.iter().any(|method| path.as_ref() == method.as_bytes()))
                && pseudo
                    .authority
                    .as_ref()
                    .is_some_and(|value| socket_authority(value.as_ref(), socket))
            {
                pseudo.set_authority(BytesStr::try_from(Bytes::from_static(b"localhost"))?);
            }
            // Rebuilding the header drops padding and the deprecated HEADERS
            // priority field. Neither contributes to the DATA window.
            let mut headers = h2::frame::Headers::new(stream, pseudo, fields);
            if end_stream {
                headers.set_end_stream();
            }
            poll_fn(|cx| codec.poll_ready(cx)).await?;
            codec.buffer(Frame::Headers(headers))?;
            poll_fn(|cx| codec.flush(cx)).await?;
            raw = std::mem::take(codec.get_mut().reader_mut().get_mut());
        } else {
            codec.get_mut().writer_mut().write_all(&raw).await?;
        }
        raw.clear();
    }
    poll_fn(|cx| codec.shutdown(cx)).await?;
    Ok(())
}

async fn append_frame(
    reader: &mut (impl AsyncRead + Unpin),
    raw: &mut Vec<u8>,
) -> Result<Option<[u8; 2]>> {
    let mut header = [0; HEADER_LEN];
    if reader.read(&mut header[..1]).await? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut header[1..]).await?;
    let len = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
    ensure!(
        len <= DEFAULT_MAX_FRAME_SIZE as usize && raw.len() + HEADER_LEN + len <= MAX_HEADER_BLOCK,
        "oversized device plugin HTTP/2 frame or header sequence"
    );
    raw.extend_from_slice(&header);
    let start = raw.len();
    raw.resize(start + len, 0);
    reader.read_exact(&mut raw[start..]).await?;
    Ok(Some([header[3], header[4]]))
}
