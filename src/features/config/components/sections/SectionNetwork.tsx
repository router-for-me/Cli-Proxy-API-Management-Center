import { useTranslation } from 'react-i18next';
import type { VisualConfigValues } from '@/types/visualConfig';
import { CONFIG_TAB_ICONS, SECTION_INDEX_LABELS } from '../../constants';
import type { ConfigSectionProps } from '../../types';
import { SectionCard } from '../SectionCard';
import {
  BlockSetting,
  SelectSetting,
  SettingList,
  TextSetting,
  ToggleSetting,
} from '../fields/FieldPrimitives';
import { ProxyUrlField } from '../fields/sharedFields';
import { getValidationMessage } from '../blocks/shared';
import { StringListEditor } from '../blocks/StringListEditor';

const Icon = CONFIG_TAB_ICONS.network;

type RoutingStrategy = VisualConfigValues['routingStrategy'];
type DisableImageGeneration = VisualConfigValues['disableImageGeneration'];
type RebindOn = VisualConfigValues['routingSessionAffinityRebindOn'];

/** 02 网络配置：代理、重试、路由策略、图像生成开关与网络行为开关。 */
export function SectionNetwork({
  values,
  validationErrors,
  disabled,
  animateIn,
  onChange,
}: ConfigSectionProps) {
  const { t } = useTranslation();
  const tlsHandshakeTimeoutError = getValidationMessage(
    t,
    validationErrors?.tlsHandshakeTimeoutSeconds
  );
  // 空 / <=0 即不限制（后端语义）：输入框内标「已禁用」，校验出错时让位给错误信息。
  const isTlsHandshakeTimeoutOff =
    !tlsHandshakeTimeoutError && Number(values.tlsHandshakeTimeoutSeconds) <= 0;

  const routingStrategyOptions: Array<{ value: RoutingStrategy; label: string }> = [
    {
      value: 'round-robin',
      label: t('config_management.visual.sections.network.strategy_round_robin'),
    },
    {
      value: 'weighted-round-robin',
      label: t('config_management.visual.sections.network.strategy_weighted_round_robin'),
    },
    {
      value: 'fill-first',
      label: t('config_management.visual.sections.network.strategy_fill_first'),
    },
    {
      value: 'soonest-quota-reset',
      label: t('config_management.visual.sections.network.strategy_soonest_quota_reset'),
    },
  ];

  const rebindOnOptions: Array<{ value: RebindOn; label: string }> = [
    {
      value: 'any',
      label: t('config_management.visual.additions.routingSessionAffinityRebindOn.any'),
    },
    {
      value: 'quota',
      label: t('config_management.visual.additions.routingSessionAffinityRebindOn.quota'),
    },
    {
      value: 'never',
      label: t('config_management.visual.additions.routingSessionAffinityRebindOn.never'),
    },
  ];

  const disableImageGenerationOptions: Array<{ value: DisableImageGeneration; label: string }> = [
    {
      value: 'false',
      label: t('config_management.visual.sections.network.disable_image_generation_false'),
    },
    {
      value: 'true',
      label: t('config_management.visual.sections.network.disable_image_generation_true'),
    },
    {
      value: 'chat',
      label: t('config_management.visual.sections.network.disable_image_generation_chat'),
    },
    {
      value: 'passthrough',
      label: t('config_management.visual.sections.network.disable_image_generation_passthrough'),
    },
  ];

  return (
    <SectionCard
      indexLabel={SECTION_INDEX_LABELS.network}
      icon={<Icon size={16} />}
      title={t('config_management.visual.sections.network.title')}
      animateIn={animateIn}
    >
      <SettingList>
        <ProxyUrlField values={values} disabled={disabled} onChange={onChange} wide />
        <TextSetting
          fieldId="requestRetry"
          size="sm"
          label={t('config_management.visual.sections.network.request_retry')}
          type="number"
          placeholder="3"
          value={values.requestRetry}
          onChange={(requestRetry) => onChange({ requestRetry })}
          disabled={disabled}
          error={getValidationMessage(t, validationErrors?.requestRetry)}
        />
        <TextSetting
          fieldId="maxRetryCredentials"
          size="sm"
          label={t('config_management.visual.sections.network.max_retry_credentials')}
          description={t('config_management.visual.sections.network.max_retry_credentials_hint')}
          type="number"
          placeholder="0"
          value={values.maxRetryCredentials}
          onChange={(maxRetryCredentials) => onChange({ maxRetryCredentials })}
          disabled={disabled}
          error={getValidationMessage(t, validationErrors?.maxRetryCredentials)}
        />
        <TextSetting
          fieldId="maxRetryInterval"
          size="sm"
          label={t('config_management.visual.sections.network.max_retry_interval')}
          description={t('config_management.visual.sections.network.max_retry_interval_hint')}
          type="number"
          placeholder="30"
          value={values.maxRetryInterval}
          onChange={(maxRetryInterval) => onChange({ maxRetryInterval })}
          disabled={disabled}
          error={getValidationMessage(t, validationErrors?.maxRetryInterval)}
        />
        <TextSetting
          fieldId="tlsHandshakeTimeoutSeconds"
          size="sm"
          label={t('config_management.visual.additions.tlsHandshakeTimeoutSeconds.label')}
          description={t('config_management.visual.additions.tlsHandshakeTimeoutSeconds.hint')}
          type="number"
          placeholder="0"
          value={values.tlsHandshakeTimeoutSeconds}
          onChange={(tlsHandshakeTimeoutSeconds) => onChange({ tlsHandshakeTimeoutSeconds })}
          disabled={disabled}
          error={tlsHandshakeTimeoutError}
          adornment={
            isTlsHandshakeTimeoutOff
              ? t('config_management.visual.sections.streaming.disabled')
              : undefined
          }
        />
        <TextSetting
          fieldId="authAutoRefreshWorkers"
          size="sm"
          label={t('config_management.visual.sections.network.auth_auto_refresh_workers')}
          description={t(
            'config_management.visual.sections.network.auth_auto_refresh_workers_hint'
          )}
          type="number"
          placeholder="16"
          value={values.authAutoRefreshWorkers}
          onChange={(authAutoRefreshWorkers) => onChange({ authAutoRefreshWorkers })}
          disabled={disabled}
          error={getValidationMessage(t, validationErrors?.authAutoRefreshWorkers)}
        />
        <SelectSetting
          fieldId="routingStrategy"
          label={t('config_management.visual.sections.network.routing_strategy')}
          description={
            values.routingStrategy === 'soonest-quota-reset'
              ? t('config_management.visual.sections.network.strategy_soonest_quota_reset_hint')
              : undefined
          }
          value={values.routingStrategy}
          options={routingStrategyOptions}
          disabled={disabled}
          onChange={(routingStrategy) => onChange({ routingStrategy })}
        />
        <SelectSetting
          fieldId="disableImageGeneration"
          label={t('config_management.visual.sections.network.disable_image_generation')}
          value={values.disableImageGeneration}
          options={disableImageGenerationOptions}
          disabled={disabled}
          onChange={(disableImageGeneration) => onChange({ disableImageGeneration })}
        />
        <TextSetting
          fieldId="gptImage2BaseModel"
          label={t('config_management.visual.sections.network.gpt_image_2_base_model')}
          description={t('config_management.visual.sections.network.gpt_image_2_base_model_hint')}
          placeholder="gpt-5.4-mini"
          value={values.gptImage2BaseModel}
          onChange={(gptImage2BaseModel) => onChange({ gptImage2BaseModel })}
          disabled={disabled}
        />
        <TextSetting
          fieldId="routingSessionAffinityTTL"
          size="sm"
          label={t('config_management.visual.sections.network.session_affinity_ttl')}
          placeholder="1h"
          value={values.routingSessionAffinityTTL}
          onChange={(routingSessionAffinityTTL) => onChange({ routingSessionAffinityTTL })}
          disabled={disabled}
        />
        <SelectSetting
          fieldId="routingSessionAffinityRebindOn"
          label={t('config_management.visual.additions.routingSessionAffinityRebindOn.label')}
          description={t('config_management.visual.additions.routingSessionAffinityRebindOn.hint')}
          value={values.routingSessionAffinityRebindOn}
          options={rebindOnOptions}
          disabled={disabled}
          onChange={(routingSessionAffinityRebindOn) =>
            onChange({ routingSessionAffinityRebindOn })
          }
        />
        <BlockSetting
          fieldId="routingSessionAffinityRebindOnModels"
          label={t('config_management.visual.additions.routingSessionAffinityRebindOnModels.label')}
          description={t(
            'config_management.visual.additions.routingSessionAffinityRebindOnModels.hint'
          )}
        >
          <StringListEditor
            value={values.routingSessionAffinityRebindOnModels}
            disabled={disabled}
            placeholder="claude-opus-4-1"
            inputAriaLabel={t(
              'config_management.visual.additions.routingSessionAffinityRebindOnModels.label'
            )}
            onChange={(routingSessionAffinityRebindOnModels) =>
              onChange({ routingSessionAffinityRebindOnModels })
            }
          />
        </BlockSetting>
      </SettingList>

      <SettingList>
        <ToggleSetting
          fieldId="routingSessionAffinitySubagents"
          label={t('config_management.visual.additions.routingSessionAffinitySubagents.label')}
          description={t('config_management.visual.additions.routingSessionAffinitySubagents.hint')}
          checked={values.routingSessionAffinitySubagents}
          disabled={disabled}
          onChange={(routingSessionAffinitySubagents) =>
            onChange({ routingSessionAffinitySubagents })
          }
        />
        <ToggleSetting
          fieldId="saveCooldownStatus"
          label={t('config_management.visual.additions.saveCooldownStatus.label')}
          description={t('config_management.visual.additions.saveCooldownStatus.hint')}
          checked={values.saveCooldownStatus}
          disabled={disabled}
          onChange={(saveCooldownStatus) => onChange({ saveCooldownStatus })}
        />
        <TextSetting
          fieldId="transientErrorCooldownSeconds"
          size="sm"
          label={t('config_management.visual.additions.transientErrorCooldownSeconds.label')}
          description={t('config_management.visual.additions.transientErrorCooldownSeconds.hint')}
          type="number"
          value={values.transientErrorCooldownSeconds}
          onChange={(transientErrorCooldownSeconds) => onChange({ transientErrorCooldownSeconds })}
          disabled={disabled}
          error={getValidationMessage(t, validationErrors?.transientErrorCooldownSeconds)}
        />
        <TextSetting
          fieldId="videoResultAuthCacheTTL"
          size="sm"
          label={t('config_management.visual.additions.videoResultAuthCacheTTL.label')}
          description={t('config_management.visual.additions.videoResultAuthCacheTTL.hint')}
          value={values.videoResultAuthCacheTTL}
          onChange={(videoResultAuthCacheTTL) => onChange({ videoResultAuthCacheTTL })}
          disabled={disabled}
          error={getValidationMessage(t, validationErrors?.videoResultAuthCacheTTL)}
        />
        <ToggleSetting
          fieldId="forceModelPrefix"
          label={t('config_management.visual.sections.network.force_model_prefix')}
          description={t('config_management.visual.sections.network.force_model_prefix_desc')}
          checked={values.forceModelPrefix}
          disabled={disabled}
          onChange={(forceModelPrefix) => onChange({ forceModelPrefix })}
        />
        <ToggleSetting
          fieldId="passthroughHeaders"
          label={t('config_management.visual.sections.network.passthrough_headers')}
          checked={values.passthroughHeaders}
          disabled={disabled}
          onChange={(passthroughHeaders) => onChange({ passthroughHeaders })}
        />
        <ToggleSetting
          fieldId="disableCooling"
          label={t('config_management.visual.sections.network.disable_cooling')}
          description={t('config_management.visual.sections.network.disable_cooling_desc')}
          checked={values.disableCooling}
          disabled={disabled}
          onChange={(disableCooling) => onChange({ disableCooling })}
        />
        <ToggleSetting
          fieldId="routingSessionAffinity"
          label={t('config_management.visual.sections.network.session_affinity')}
          checked={values.routingSessionAffinity}
          disabled={disabled}
          onChange={(routingSessionAffinity) => onChange({ routingSessionAffinity })}
        />
        <ToggleSetting
          fieldId="wsAuth"
          label={t('config_management.visual.sections.network.ws_auth')}
          description={t('config_management.visual.sections.network.ws_auth_desc')}
          checked={values.wsAuth}
          disabled={disabled}
          onChange={(wsAuth) => onChange({ wsAuth })}
        />
      </SettingList>
    </SectionCard>
  );
}
