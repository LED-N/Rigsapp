//! HID devices are only reached on Windows: elsewhere, none is found (so that the workspace
//! still compiles there).

pub mod pnp {
    use std::io;

    pub fn hid_paths() -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }

    #[derive(Debug, Clone, Copy)]
    pub struct Node;

    impl Node {
        pub fn of_path(_path: &str) -> Option<Self> {
            None
        }

        pub fn parent(self) -> Option<Self> {
            None
        }

        pub fn instance_id(self) -> Option<String> {
            None
        }

        pub fn container(self) -> Option<String> {
            None
        }

        pub fn hardware_ids(self) -> Vec<String> {
            Vec::new()
        }

        pub fn reported_name(self) -> Option<String> {
            None
        }
    }
}

pub mod hid_file {
    use std::io;
    use std::time::Duration;

    pub struct HidFile;

    impl HidFile {
        pub(crate) fn gamepad_output(_: &str, _: (u16, u16), _: &[u16]) -> io::Result<(Self, usize)> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn open(_path: &str) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn output_len(&self) -> usize {
            0
        }

        pub fn feature_len(&self) -> usize {
            0
        }

        pub fn settings_only(_path: &str, _length: usize) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn write(&mut self, _report: &[u8]) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn write_by_control(&mut self, _report: &[u8]) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn send_feature(&mut self, _report: &[u8]) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn read_feature(&mut self, _report_id: u8) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn read_input(&mut self, _report_id: u8) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    pub fn read_any(_files: &mut [HidFile], _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
