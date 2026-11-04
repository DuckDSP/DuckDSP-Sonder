//! Module solo (ADR 0008): spare instances of the section's modules, so
//! a soloed module can hear the plugin's input alone while the master
//! keeps running through the real chain. Allocated in `prepare`; only
//! the soloed one runs, set from the current state when the solo starts
//! and kept in step with parameter changes during it.

use mastering_dsp::{
    Compressor, DynamicEq, Exciter, MultibandDynamics, ParametricEq, StereoImager, StereoProcessor,
};
use mastering_protocol::{
    ChainModule, CompressorSettings, DYN_EQ_BAND_COUNT, DynEqBand, EQ_BAND_COUNT, EngineState,
    EqBand, ExciterSettings, ImagerSettings, ModuleId, MultibandSettings, ParamId,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct SoloModules {
    eq: ParametricEq,
    dyn_eq: DynamicEq,
    comp: Compressor,
    mb: MultibandDynamics,
    imager: StereoImager,
    exciter: Exciter,
}

/// Parameter module of a section module.
pub(crate) fn module_id(m: ChainModule) -> ModuleId {
    match m {
        ChainModule::Eq => ModuleId::Eq,
        ChainModule::DynamicEq => ModuleId::DynamicEq,
        ChainModule::Compressor => ModuleId::Compressor,
        ChainModule::Multiband => ModuleId::Multiband,
        ChainModule::Imager => ModuleId::Imager,
        ChainModule::Exciter => ModuleId::Exciter,
    }
}

impl SoloModules {
    pub(crate) fn prepare(&mut self, sample_rate: f64, n: usize) {
        self.eq.prepare(sample_rate, n);
        self.dyn_eq.prepare(sample_rate, n);
        self.comp.prepare(sample_rate, n);
        self.mb.prepare(sample_rate, n);
        self.imager.prepare(sample_rate, n);
        self.exciter.prepare(sample_rate, n);
    }

    /// Start of a solo: `m` jumps to `c` with clear state. Real-time safe.
    pub(crate) fn start(&mut self, m: ChainModule, c: &EngineState) {
        match m {
            ChainModule::Eq => {
                let b: [EqBand; EQ_BAND_COUNT] = std::array::from_fn(|i| EqBand::from_state(c, i));
                self.eq.snap(&b, c.get(ParamId::EQ_BYPASS) >= 0.5);
                self.eq.reset();
            }
            ChainModule::DynamicEq => {
                let b: [DynEqBand; DYN_EQ_BAND_COUNT] =
                    std::array::from_fn(|i| DynEqBand::from_state(c, i));
                self.dyn_eq.snap(&b, c.get(ParamId::DYN_EQ_BYPASS) >= 0.5);
                self.dyn_eq.reset();
            }
            ChainModule::Compressor => {
                self.comp.snap(&CompressorSettings::from_state(c));
                self.comp.reset();
            }
            ChainModule::Multiband => {
                self.mb.snap(&MultibandSettings::from_state(c));
                self.mb.reset();
            }
            ChainModule::Imager => {
                self.imager.snap(&ImagerSettings::from_state(c));
                self.imager.reset();
            }
            ChainModule::Exciter => {
                self.exciter.snap(&ExciterSettings::from_state(c));
                self.exciter.reset();
            }
        }
    }

    /// A parameter of `m` changed during its solo: smoothed, like the
    /// real module. Real-time safe.
    pub(crate) fn update(&mut self, m: ChainModule, c: &EngineState) {
        match m {
            ChainModule::Eq => {
                self.eq.set_bypass(c.get(ParamId::EQ_BYPASS) >= 0.5);
                for i in 0..EQ_BAND_COUNT {
                    self.eq.set_band(i, &EqBand::from_state(c, i));
                }
            }
            ChainModule::DynamicEq => {
                self.dyn_eq.set_bypass(c.get(ParamId::DYN_EQ_BYPASS) >= 0.5);
                for i in 0..DYN_EQ_BAND_COUNT {
                    self.dyn_eq.set_band(i, &DynEqBand::from_state(c, i));
                }
            }
            ChainModule::Compressor => self.comp.set_params(&CompressorSettings::from_state(c)),
            ChainModule::Multiband => self.mb.set_params(&MultibandSettings::from_state(c)),
            ChainModule::Imager => self.imager.set_params(&ImagerSettings::from_state(c)),
            ChainModule::Exciter => self.exciter.set_params(&ExciterSettings::from_state(c)),
        }
    }

    pub(crate) fn process(&mut self, m: ChainModule, left: &mut [f32], right: &mut [f32]) {
        match m {
            ChainModule::Eq => self.eq.process(left, right),
            ChainModule::DynamicEq => self.dyn_eq.process(left, right),
            ChainModule::Compressor => self.comp.process(left, right),
            ChainModule::Multiband => self.mb.process(left, right),
            ChainModule::Imager => self.imager.process(left, right),
            ChainModule::Exciter => self.exciter.process(left, right),
        }
    }
}
