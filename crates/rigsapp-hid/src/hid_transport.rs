//! [`Transport`] implementation on the devices Windows shows.
//!
//! Windows exposes every top-level collection of a HID interface as a separate device with
//! its own path, and an output report must be written to the collection that declares it,
//! while input reports may arrive on any of them. This transport therefore opens a set of
//! collections, routes each write by report ID, and reads from all of them at once.
//!
//! Nothing polls and no thread is needed: [`Transport::read`] sleeps until a report comes, and
//! Windows keeps those that come in between. Closing the transport cancels what it waits for.

use std::time::Duration;

#[cfg(windows)]
use crate::hid_file::{HidFile, read_any};
use crate::transport::{Transport, TransportError};
#[cfg(not(windows))]
use crate::unsupported::hid_file::{HidFile, read_any};

/// One HID collection to open.
#[derive(Debug, Clone, Copy)]
pub struct CollectionSpec<'a> {
    /// Device interface path of the collection.
    pub path: &'a str,
    /// IDs of the output reports this collection accepts.
    pub output_report_ids: &'a [u8],
}

/// A set of HID collections of one device, seen as a single [`Transport`].
pub struct HidTransport {
    files: Vec<HidFile>,
    /// The output report IDs of each of `files`.
    output_report_ids: Vec<Vec<u8>>,
    /// Answers instead of the files, in the tests that open any device ([`crate::nonsense`]).
    #[cfg(test)]
    double: Option<Box<dyn Transport + Send>>,
}

impl HidTransport {
    #[cfg(test)]
    fn double(ids: &[&[u8]]) -> Option<Self> {
        Some(Self {
            files: Vec::new(),
            output_report_ids: ids.iter().map(|ids| ids.to_vec()).collect(),
            double: Some(crate::nonsense::opened()?),
        })
    }

    pub fn open(collections: &[CollectionSpec<'_>]) -> Result<Self, TransportError> {
        #[cfg(test)]
        if let Some(double) = Self::double(&collections.iter().map(|of| of.output_report_ids).collect::<Vec<_>>()) {
            return Ok(double);
        }
        // `collect` into a `Result`: stops at the first collection that does not open, and
        // closes the ones before it.
        let files = collections
            .iter()
            .map(|collection| HidFile::open(collection.path))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            files,
            output_report_ids: collections
                .iter()
                .map(|collection| collection.output_report_ids.to_vec())
                .collect(),
            #[cfg(test)]
            double: None,
        })
    }

    /// One collection without report IDs, for its feature reports of `length` bytes only: nothing
    /// that is typed or clicked can be read through it (see `HidFile::settings_only`).
    pub fn settings_only(path: &str, length: usize) -> Result<Self, TransportError> {
        #[cfg(test)]
        if let Some(double) = Self::double(&[&[0]]) {
            return Ok(double);
        }
        Ok(Self {
            files: vec![HidFile::settings_only(path, length)?],
            output_report_ids: vec![vec![0]],
            #[cfg(test)]
            double: None,
        })
    }

    /// The gamepad collection of a controller, to give it settings: what is pressed cannot be read
    /// through it.
    pub(crate) fn gamepad(
        path: &str,
        product: (u16, u16),
        sizes: &[u16],
        report_ids: &[u8],
    ) -> Result<Self, TransportError> {
        #[cfg(test)]
        if let Some(double) = Self::double(&[report_ids]) {
            return Ok(double);
        }
        Ok(Self {
            files: vec![HidFile::gamepad_output(path, product, sizes)?.0],
            output_report_ids: vec![report_ids.to_vec()],
            #[cfg(test)]
            double: None,
        })
    }

    #[cfg(windows)]
    pub(crate) fn vendor_pair(
        collection: &crate::listing::Collection,
        input: u8,
        output: u8,
        length: u16,
    ) -> Result<Self, TransportError> {
        let file = HidFile::open(&collection.path)?;
        if !file.has_vendor_pair(
            (collection.vendor_id, collection.product_id),
            (collection.usage_page, collection.usage),
            (input, output),
            length,
        ) {
            return Err(TransportError::NoOutputFor(output));
        }
        Ok(Self {
            files: vec![file],
            output_report_ids: vec![vec![output]],
            #[cfg(test)]
            double: None,
        })
    }

    /// How long the reports of the first collection are, `(output, feature)`: 0, it takes none.
    /// Windows knows it, the device is not asked. `None` in the tests.
    pub(crate) fn lengths(&self) -> Option<(usize, usize)> {
        let file = self.files.first()?;
        Some((file.output_len(), file.feature_len()))
    }

    /// The collection that takes `report`, by its ID.
    fn file_for(&mut self, report: &[u8]) -> Result<&mut HidFile, TransportError> {
        let &report_id = report.first().ok_or(TransportError::EmptyReport)?;
        let index = self
            .output_report_ids
            .iter()
            .position(|ids| ids.contains(&report_id))
            .ok_or(TransportError::NoOutputFor(report_id))?;
        Ok(&mut self.files[index])
    }
}

impl Transport for HidTransport {
    fn can_write(&self, report_id: u8) -> bool {
        self.output_report_ids.iter().any(|ids| ids.contains(&report_id))
    }

    fn output_len(&self, report_id: u8) -> Option<usize> {
        let at = self.output_report_ids.iter().position(|ids| ids.contains(&report_id))?;
        Some(self.files.get(at)?.output_len()).filter(|&len| len > 0)
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        #[cfg(test)]
        if let Some(double) = &mut self.double {
            return double.write(report);
        }
        Ok(self.file_for(report)?.write(report)?)
    }

    fn write_by_control(&mut self, report: &[u8]) -> Result<(), TransportError> {
        #[cfg(test)]
        if let Some(double) = &mut self.double {
            return double.write_by_control(report);
        }
        Ok(self.file_for(report)?.write_by_control(report)?)
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        #[cfg(test)]
        if let Some(double) = &mut self.double {
            return double.send_feature(report);
        }
        Ok(self.file_for(report)?.send_feature(report)?)
    }

    fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        #[cfg(test)]
        if let Some(double) = &mut self.double {
            return double.read_feature(report_id);
        }
        Ok(self.file_for(&[report_id])?.read_feature(report_id)?)
    }

    fn read_input(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        #[cfg(test)]
        if let Some(double) = &mut self.double {
            return double.read_input(report_id);
        }
        Ok(self.file_for(&[report_id])?.read_input(report_id)?)
    }

    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        #[cfg(test)]
        if let Some(double) = &mut self.double {
            return double.read(timeout);
        }
        read_any(&mut self.files, timeout).map_err(|error| TransportError::Disconnected(error.to_string()))
    }
}
