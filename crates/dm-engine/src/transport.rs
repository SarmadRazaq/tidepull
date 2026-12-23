//! TCP connections that notice cancellation while waiting for data.
//!
//! ureq's own way (`Agent::shutdown`, which shuts the socket down from another thread)
//! does not wake a blocked read on Windows: the read ends only at its timeout. This
//! connector waits in short slices with `WSAPoll` instead and checks a flag in between.
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::os::windows::io::AsRawSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout, Transport,
};
use ureq::{Error, Timeout};
use windows_sys::Win32::Networking::WinSock::{WSAPoll, POLLRDNORM, SOCKET, WSAPOLLFD};

const SLICE: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub struct TcpConnector {
    pub cancel: Arc<AtomicBool>,
}

fn cancelled(flag: &AtomicBool) -> Result<(), Error> {
    if flag.load(Ordering::Acquire) {
        return Err(io::Error::from(io::ErrorKind::ConnectionAborted).into());
    }
    Ok(())
}

impl<In: Transport> Connector<In> for TcpConnector {
    type Out = Either<In, TcpTransport>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, Error> {
        if let Some(t) = chained {
            return Ok(Some(Either::A(t)));
        }
        let budget = details
            .timeout
            .not_zero()
            .map_or(Duration::from_secs(60), |d| *d);
        let t0 = Instant::now();
        let mut last = Error::ConnectionFailed;
        let count = details.addrs.len();
        for (i, addr) in details.addrs.iter().enumerate() {
            cancelled(&self.cancel)?;
            let left = budget.saturating_sub(t0.elapsed());
            if left.is_zero() {
                return Err(Error::Timeout(Timeout::Connect));
            }
            // Half of what is left, so one dead address does not use up everything.
            let share = if i + 1 == count { left } else { left / 2 };
            match TcpStream::connect_timeout(addr, share.max(Duration::from_millis(10))) {
                Ok(stream) => {
                    cancelled(&self.cancel)?;
                    stream.set_nodelay(true)?;
                    let c = details.config;
                    return Ok(Some(Either::B(TcpTransport {
                        stream,
                        cancel: self.cancel.clone(),
                        buffers: LazyBuffers::new(c.input_buffer_size(), c.output_buffer_size()),
                    })));
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    last = Error::Timeout(Timeout::Connect)
                }
                Err(e) => last = e.into(),
            }
        }
        Err(last)
    }
}

pub struct TcpTransport {
    stream: TcpStream,
    cancel: Arc<AtomicBool>,
    buffers: LazyBuffers,
}

impl std::fmt::Debug for TcpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TcpTransport")
    }
}

/// Waits until the socket has data, was closed or failed. `false` if nothing happened.
fn readable(s: &TcpStream, wait: Duration) -> io::Result<bool> {
    let mut p = WSAPOLLFD {
        fd: s.as_raw_socket() as SOCKET,
        events: POLLRDNORM,
        revents: 0,
    };
    // Rounded up, so a short rest is not a busy loop.
    let ms = wait.as_millis().min(1000) as i32 + 1;
    // SAFETY: one valid entry, and the socket stays open during the call.
    match unsafe { WSAPoll(&mut p, 1, ms) } {
        0 => Ok(false),
        n if n > 0 => Ok(true),
        _ => Err(io::Error::last_os_error()),
    }
}

impl Transport for TcpTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        cancelled(&self.cancel)?;
        let timeout = timeout.for_write();
        // Requests are small and fit in the socket's buffer, so this hardly ever waits.
        self.stream
            .set_write_timeout(timeout.not_zero().map(|d| *d))?;
        let out = &self.buffers.output()[..amount];
        (&self.stream).write_all(out).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Error::Timeout(timeout.reason),
            _ => e.into(),
        })
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        let timeout = timeout.for_read();
        if timeout.after.is_zero() {
            return Err(Error::Timeout(timeout.reason));
        }
        let limit = timeout.not_zero().map(|d| *d);
        let t0 = Instant::now();
        loop {
            cancelled(&self.cancel)?;
            let left = match limit {
                Some(l) => l.saturating_sub(t0.elapsed()),
                None => SLICE,
            };
            if left.is_zero() {
                return Err(Error::Timeout(timeout.reason));
            }
            if readable(&self.stream, left.min(SLICE))? {
                break;
            }
        }
        let n = loop {
            match (&self.stream).read(self.buffers.input_append_buf()) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => break r?,
            }
        };
        self.buffers.input_appended(n);
        Ok(n > 0)
    }

    fn is_open(&mut self) -> bool {
        // Connections are used once and never pooled.
        false
    }
}
