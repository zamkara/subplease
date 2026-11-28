//! Message identifiers. Each maps to a key in `locales/en.txt`; the tests in
//! `i18n` fail if the catalog and this list diverge.

macro_rules! messages {
    ($($variant:ident => $key:literal,)*) => {
        /// A user-visible message.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Msg {
            $($variant,)*
        }

        impl Msg {
            pub const ALL: &'static [Msg] = &[$(Msg::$variant,)*];

            pub fn key(self) -> &'static str {
                match self {
                    $(Msg::$variant => $key,)*
                }
            }
        }
    };
}

messages! {
    Help => "help",
    Version => "version",
    LanguagesSubtitleHeader => "languages.subtitle_header",
    LanguagesUiHeader => "languages.ui_header",
    LanguagesRow => "languages.row",

    ErrorPrefix => "error.prefix",
    ErrorHint => "error.hint_help",
    ErrorUnknownOption => "error.unknown_option",
    ErrorMissingValue => "error.missing_value",
    ErrorMissingPath => "error.missing_path",
    ErrorUnexpectedArgument => "error.unexpected_argument",
    ErrorInvalidUtf8 => "error.invalid_utf8_argument",
    ErrorMissingConfigCommand => "error.missing_config_command",
    ErrorUnknownConfigCommand => "error.unknown_config_command",
    ErrorMissingLanguage => "error.missing_language",
    ErrorInvalidLanguage => "error.invalid_language",
    ErrorInvalidUiLanguage => "error.invalid_ui_language",
    ErrorPathInaccessible => "error.path_inaccessible",
    ErrorUnsupportedFile => "error.unsupported_file",
    ErrorConfigNoHome => "error.config_no_home",
    ErrorConfigRead => "error.config_read",
    ErrorConfigWrite => "error.config_write",
    ErrorNoKey => "error.no_key",
    ErrorKeyEmpty => "error.key_empty",
    ErrorKeyTooLong => "error.key_too_long",
    ErrorKeyInvalid => "error.key_invalid",
    ErrorStdinRead => "error.stdin_read",

    ConfigCreated => "config.created",
    ConfigMigrated => "config.migrated",
    ConfigPermissionsFixed => "config.permissions_fixed",
    ConfigUnknownSetting => "config.unknown_setting",
    ConfigMalformedLine => "config.malformed_line",
    ConfigInvalidStoredKey => "config.invalid_stored_key",
    ConfigShow => "config.show",
    ConfigKeySet => "config.key_state_set",
    ConfigKeyMissing => "config.key_state_missing",
    ConfigKeyFromEnv => "config.key_state_env",
    ConfigKeyPrompt => "config.key_prompt",
    ConfigKeyEchoWarning => "config.key_echo_warning",
    ConfigKeySaved => "config.key_saved",
    ConfigKeyRemoved => "config.key_removed",
    ConfigLanguageSaved => "config.language_saved",
    ConfigLanguageAuto => "config.language_auto_saved",
    ConfigUiLanguageSaved => "config.ui_language_saved",
    ConfigUiLanguageAuto => "config.ui_language_auto_saved",
    ConfigAuto => "config.auto",

    RunLanguage => "run.language",
    SourceCli => "run.source.cli",
    SourceConfig => "run.source.config",
    SourceLocale => "run.source.locale",
    SourceFallback => "run.source.fallback",
    RunDryRun => "run.dry_run",
    RunNoVideos => "run.no_videos",
    RunStaleTemp => "run.stale_temp_removed",
    RunSkippedUnreadable => "run.skipped_unreadable",
    RunSkippedOutside => "run.skipped_outside",
    RunSkippedSample => "run.skipped_sample",
    RunProbeProblem => "run.probe_problem",
    ProbeDamaged => "run.probe_damaged",
    RunSearching => "run.searching",

    OutcomeVerified => "outcome.verified",
    OutcomeRetimed => "outcome.retimed",
    OutcomeWouldRetime => "outcome.would_retime",
    OutcomeDownloaded => "outcome.downloaded",
    OutcomeWouldDownload => "outcome.would_download",
    OutcomeReplaced => "outcome.replaced",
    OutcomeWouldReplace => "outcome.would_replace",
    OutcomeUnverified => "outcome.unverified",
    OutcomeUnresolved => "outcome.unresolved",

    EvidenceReference => "evidence.reference",
    EvidenceConsensus => "evidence.consensus",
    EvidenceUnverified => "evidence.unverified",

    ReasonNoReference => "reason.no_reference",
    ReasonSidecarTiming => "reason.sidecar_timing",
    ReasonTooFewCues => "reason.too_few_cues",
    ReasonExistingMismatch => "reason.existing_mismatch",
    ReasonExistingIncomplete => "reason.existing_incomplete",
    ReasonExistingUncertain => "reason.existing_uncertain",
    ReasonExistingUnreadable => "reason.existing_unreadable",
    ReasonNoIdentity => "reason.no_identity",
    ReasonTitleNotFound => "reason.title_not_found",
    ReasonSeasonNotFound => "reason.season_not_found",
    ReasonTitleAmbiguous => "reason.title_ambiguous",
    ReasonNoListings => "reason.no_listings",
    ReasonNoCandidates => "reason.no_candidates",
    ReasonDoubleEpisode => "reason.double_episode",
    ReasonDurationMismatch => "reason.duration_mismatch",
    ReasonBestAlignment => "reason.best_alignment",
    ReasonLabelConflict => "reason.label_conflict",
    ReasonUnverifiedCandidate => "reason.unverified_candidate",
    ReasonPostCheckFailed => "reason.post_check_failed",
    ReasonWriteFailed => "reason.write_failed",
    ReasonOffline => "reason.offline",
    ReasonNoKey => "reason.no_key",
    ReasonApi => "reason.api",
    ReasonStopped => "reason.stopped",

    ApiKeyRejected => "api.key_rejected",
    ApiRateLimited => "api.rate_limited",
    ApiNotFound => "api.not_found",
    ApiBadRequest => "api.bad_request",
    ApiStatus => "api.status",
    ApiService => "api.service",
    ApiTimeout => "api.timeout",
    ApiNetwork => "api.network",
    ApiInterrupted => "api.interrupted",
    ApiBadResponse => "api.bad_response",
    ApiTooLarge => "api.too_large",
    ApiBadBaseUrl => "api.bad_base_url",

    VerboseReference => "verbose.reference",
    VerboseNoReference => "verbose.no_reference",
    VerboseTitle => "verbose.title",
    VerboseListings => "verbose.listings",
    VerboseCandidate => "verbose.candidate",
    VerboseArchiveError => "verbose.archive_error",
    VerboseSkippedEntry => "verbose.skipped_entry",
    VerboseUnparsedEntry => "verbose.unparsed_entry",

    ArchiveUnsupportedContainer => "archive.unsupported_container",
    ArchiveMalformed => "archive.malformed",
    ArchiveTooLarge => "archive.too_large",
    ArchiveZip64 => "archive.zip64",
    SkipEncrypted => "skip.encrypted",
    SkipCompression => "skip.compression",
    SkipUnsafeName => "skip.unsafe_name",
    SkipUnsupportedFormat => "skip.unsupported_format",
    SkipTooLarge => "skip.too_large",
    SkipSuspiciousRatio => "skip.suspicious_ratio",
    SkipCorrupt => "skip.corrupt",
    SkipNotSubtitle => "skip.not_subtitle",
    ParseUnsupportedEncoding => "parse.unsupported_encoding",
    ParseEmpty => "parse.empty",
    ParseBinary => "parse.binary",
    ParseUnsupportedFormat => "parse.unsupported_format",
    ParseNotSubtitle => "parse.not_subtitle",
    ParseNoCues => "parse.no_cues",
    ParseTooLarge => "parse.too_large",

    Summary => "summary",
    SummaryUnverifiedInstalls => "summary.unverified_installs",
    SummaryDryRun => "summary.dry_run",
}
