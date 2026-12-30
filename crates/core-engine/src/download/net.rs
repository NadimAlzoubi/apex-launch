//! One request over the HTTP client that is part of Windows: its TLS, its
//! certificates and its proxy settings, through safe calls only.
//!
//! Windows works asynchronously here. A thread waits for the answer on a
//! channel, holds no lock meanwhile, and looks for a stop ten times a second.

use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, bounded};
use windows::Foundation::Uri;
use windows::Storage::Streams::{Buffer, DataReader, IInputStream, InputStreamOptions};
use windows::Web::Http::Filters::{
    HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior, HttpCookieUsageBehavior,
};
use windows::Web::Http::{
    HttpClient, HttpCompletionOption, HttpMethod, HttpRequestMessage, HttpResponseMessage, HttpVersion,
};
use windows::core::{HSTRING, RuntimeType};
use windows_future::{AsyncOperationWithProgressCompletedHandler, IAsyncOperationWithProgress};

const BLOCK: u32 = 256 * 1024;
const GLANCE: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Asked to stop.
    Stopped,
    /// The certificate of the server is not in order. Trying again is no help.
    Untrusted(String),
    /// May work later.
    Broken(String),
}

impl From<windows::core::Error> for Fault {
    fn from(error: windows::core::Error) -> Self {
        let code = error.code().0 as u32;
        let text = error.message().trim().trim_end_matches('.').to_owned();
        let text = if text.is_empty() { format!("error {code:#010X}") } else { text };
        match code {
            // The WinINet codes for dates, names, authorities and revocation.
            0x8007_2F05
            | 0x8007_2F06
            | 0x8007_2F0D
            | 0x8007_2F17
            | 0x8007_2F19
            | 0x8007_2F8F
            | 0x800B_0000..=0x800B_FFFF => Self::Untrusted(text),
            _ => Self::Broken(text),
        }
    }
}

fn wait<T, P>(
    operation: &IAsyncOperationWithProgress<T, P>,
    patience: Duration,
    stopped: &dyn Fn() -> bool,
) -> Result<T, Fault>
where
    T: RuntimeType + 'static,
    P: RuntimeType + 'static,
{
    let (sender, receiver) = bounded(1);
    // The other thread only rings; the result stays on this one.
    operation.SetCompleted(&AsyncOperationWithProgressCompletedHandler::new(move |_, _| {
        let _ = sender.send(());
        Ok(())
    }))?;
    let start = Instant::now();
    loop {
        match receiver.recv_timeout(GLANCE) {
            Ok(()) => return Ok(operation.GetResults()?),
            Err(RecvTimeoutError::Timeout) if stopped() => {
                let _ = operation.Cancel();
                return Err(Fault::Stopped);
            }
            Err(RecvTimeoutError::Timeout) if start.elapsed() < patience => {}
            Err(_) => {
                let _ = operation.Cancel();
                return Err(Fault::Broken("The server does not answer".into()));
            }
        }
    }
}

pub struct Client {
    http: HttpClient,
    patience: Duration,
}

/// What to ask for.
#[derive(Debug, Clone, Copy)]
pub struct Order<'a> {
    pub url: &'a str,
    /// The first byte and the one after the last.
    pub range: Option<(u64, u64)>,
    /// Only while the file still has this mark; else all of it.
    pub only_if: Option<&'a str>,
}

impl Client {
    pub fn new(connections: usize, patience: Duration) -> Result<Self, Fault> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetMaxConnectionsPerServer(connections.max(2) as u32)?;
        // Over HTTP/2 all requests would share one connection.
        filter.SetMaxVersion(HttpVersion::Http11)?;
        // Ranges count the bytes of the file, not of a packed copy.
        filter.SetAutomaticDecompression(false)?;
        filter.SetAllowUI(false)?;
        filter.SetCookieUsageBehavior(HttpCookieUsageBehavior::NoCookies)?;
        let cache = filter.CacheControl()?;
        cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        Ok(Self { http: HttpClient::Create(&filter)?, patience })
    }

    pub fn open(&self, order: Order, stopped: &dyn Fn() -> bool) -> Result<Reply, Fault> {
        let uri = Uri::CreateUri(&HSTRING::from(order.url))?;
        let request = HttpRequestMessage::Create(&HttpMethod::Get()?, &uri)?;
        let headers = request.Headers()?;
        let add = |name: &str, value: &str| {
            headers.TryAppendWithoutValidation(&HSTRING::from(name), &HSTRING::from(value))
        };
        // Says nothing about the user; some servers refuse a bare `Mozilla/5.0`.
        add("User-Agent", "Mozilla/5.0 (compatible)")?;
        add("Accept", "*/*")?;
        add("Accept-Encoding", "identity")?;
        if let Some((from, to)) = order.range {
            add("Range", &format!("bytes={from}-{}", to.saturating_sub(1)))?;
            if let Some(mark) = order.only_if {
                add("If-Range", mark)?;
            }
        }
        let sent =
            self.http.SendRequestWithOptionAsync(&request, HttpCompletionOption::ResponseHeadersRead)?;
        let message = wait(&sent, self.patience, stopped)?;
        Ok(Reply {
            status: message.StatusCode()?.0 as u16,
            message,
            body: None,
            buffer: Buffer::Create(BLOCK)?,
            patience: self.patience,
        })
    }
}

/// The head of an answer, and then its body in blocks.
pub struct Reply {
    pub status: u16,
    message: HttpResponseMessage,
    body: Option<IInputStream>,
    buffer: Buffer,
    patience: Duration,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<String> {
        let name = HSTRING::from(name);
        let general = self.message.Headers().and_then(|h| h.Lookup(&name));
        let value = general.or_else(|_| self.message.Content()?.Headers()?.Lookup(&name)).ok()?;
        let value = value.to_string_lossy().trim().to_owned();
        (!value.is_empty()).then_some(value)
    }

    /// Where the redirections led.
    pub fn url(&self) -> Option<String> {
        let uri = self.message.RequestMessage().and_then(|r| r.RequestUri()?.AbsoluteUri());
        uri.ok().map(|u| u.to_string_lossy())
    }

    /// The next bytes, replacing those in `into`; none at the end.
    pub fn read(&mut self, into: &mut Vec<u8>, stopped: &dyn Fn() -> bool) -> Result<(), Fault> {
        into.clear();
        if stopped() {
            return Err(Fault::Stopped);
        }
        let body = match &self.body {
            Some(body) => body,
            None => {
                let opened = self.message.Content()?.ReadAsInputStreamAsync()?;
                self.body.insert(wait(&opened, self.patience, stopped)?)
            }
        };
        let read = body.ReadAsync(&self.buffer, BLOCK, InputStreamOptions::Partial)?;
        let filled = wait(&read, self.patience, stopped)?;
        into.resize(filled.Length()? as usize, 0);
        if !into.is_empty() {
            DataReader::FromBuffer(&filled)?.ReadBytes(into)?;
        }
        Ok(())
    }
}

impl Drop for Reply {
    /// Ends the connection when the body was not read to its end.
    fn drop(&mut self) {
        if let Some(body) = &self.body {
            let _ = body.Close();
        }
        let _ = self.message.Close();
    }
}
