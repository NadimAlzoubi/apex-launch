//! Pictures of pages, drawn by the PDF reader that is part of Windows.

use std::path::Path;

use image::RgbaImage;
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};

/// Enough for A3 at 300 dpi; more would only exhaust the memory.
const MOST_PIXELS: f32 = 5000.0;

pub struct Renderer {
    document: PdfDocument,
}

fn failed(error: &windows::core::Error) -> String {
    format!("Windows cannot show this file: {}", error.message())
}

impl Renderer {
    /// The file is read into memory, so it can be moved or deleted meanwhile.
    pub fn open(path: &Path) -> Result<Self, String> {
        let data = std::fs::read(path).map_err(|e| format!("The file cannot be read: {e}"))?;
        Self::of(&data).or_else(|_| Self::of(&super::images::plain_copy(path)?).map_err(|e| failed(&e)))
    }

    fn of(data: &[u8]) -> windows::core::Result<Self> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        // One call with everything would copy it once more.
        for part in data.chunks(1 << 20) {
            writer.WriteBytes(part)?;
        }
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        Ok(Self { document: PdfDocument::LoadFromStreamAsync(&stream)?.join()? })
    }

    pub fn count(&self) -> u32 {
        self.document.PageCount().unwrap_or(0)
    }

    /// Width and height as seen, in units of 1/96 inch.
    pub fn size(&self, page: u32) -> (f32, f32) {
        self.document.GetPage(page).and_then(|p| p.Size()).map_or((794.0, 1123.0), |s| (s.Width, s.Height))
    }

    pub fn page_at(&self, page: u32, dpi: f32) -> Result<RgbaImage, String> {
        let (width, height) = self.size(page);
        let scale = (dpi / 96.0).min(MOST_PIXELS / width.max(height).max(1.0));
        self.page(page, (width * scale).round().max(1.0) as u32)
    }

    /// A page with this many pixels from left to right, on white.
    pub fn page(&self, page: u32, width: u32) -> Result<RgbaImage, String> {
        let draw = || -> windows::core::Result<Vec<u8>> {
            let page = self.document.GetPage(page)?;
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(width)?;
            options.SetIsIgnoringHighContrast(true)?;
            let stream = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
            let size = stream.Size()? as u32;
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
            reader.LoadAsync(size)?.join()?;
            let mut data = vec![0; size as usize];
            reader.ReadBytes(&mut data)?;
            page.Close()?;
            Ok(data)
        };
        let data = draw().map_err(|e| failed(&e))?;
        Ok(image::load_from_memory(&data).map_err(|e| e.to_string())?.into_rgba8())
    }
}
