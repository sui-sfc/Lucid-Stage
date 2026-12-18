//! PMX / VMD 共通のリトルエンディアン読み取りカーソル（範囲外アクセスでパニックしない）。

use crate::ModelError;

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub(crate) fn bytes(&mut self, n: usize, what: &'static str) -> Result<&'a [u8], ModelError> {
        if n > self.remaining() {
            return Err(ModelError::Eof {
                what,
                offset: self.pos,
            });
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub(crate) fn u8(&mut self, w: &'static str) -> Result<u8, ModelError> {
        Ok(self.bytes(1, w)?[0])
    }
    pub(crate) fn u16(&mut self, w: &'static str) -> Result<u16, ModelError> {
        let b = self.bytes(2, w)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    pub(crate) fn i32(&mut self, w: &'static str) -> Result<i32, ModelError> {
        let b = self.bytes(4, w)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub(crate) fn u32(&mut self, w: &'static str) -> Result<u32, ModelError> {
        Ok(self.i32(w)? as u32)
    }
    pub(crate) fn f32(&mut self, w: &'static str) -> Result<f32, ModelError> {
        let b = self.bytes(4, w)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub(crate) fn vec2(&mut self, w: &'static str) -> Result<[f32; 2], ModelError> {
        Ok([self.f32(w)?, self.f32(w)?])
    }
    pub(crate) fn vec3(&mut self, w: &'static str) -> Result<[f32; 3], ModelError> {
        Ok([self.f32(w)?, self.f32(w)?, self.f32(w)?])
    }
    pub(crate) fn vec4(&mut self, w: &'static str) -> Result<[f32; 4], ModelError> {
        Ok([self.f32(w)?, self.f32(w)?, self.f32(w)?, self.f32(w)?])
    }

    /// 件数を読み、1 件あたり最低 `min_size` バイトとして残量と矛盾しないか確かめる。
    pub(crate) fn count(&mut self, min_size: usize, w: &'static str) -> Result<usize, ModelError> {
        let n = self.i32(w)?;
        if n < 0 || (n as usize).saturating_mul(min_size.max(1)) > self.remaining() {
            return Err(ModelError::BadCount {
                what: w,
                count: n as i64,
                offset: self.pos,
            });
        }
        Ok(n as usize)
    }
}

/// Shift_JIS の固定長フィールド（NUL 終端）を文字列にする。
pub(crate) fn sjis(raw: &[u8]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let (s, _, _) = encoding_rs::SHIFT_JIS.decode(&raw[..end]);
    s.into_owned()
}
