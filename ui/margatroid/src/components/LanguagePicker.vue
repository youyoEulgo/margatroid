<script setup lang="ts">
import { languages, locale, setLocale, t } from '@/i18n';
</script>

<template>
  <fieldset class="language-picker">
    <legend class="field-label">{{ t('Language') }}</legend>
    <div class="languages">
      <label v-for="(name, code) in languages" :key="code" :lang="code">
        <input
          type="radio"
          name="language"
          :value="code"
          :checked="locale === code"
          @change="setLocale(code)"
        />
        <span>{{ name }}</span>
      </label>
    </div>
  </fieldset>
</template>

<style scoped>
.language-picker {
  margin: 0;
  padding: 0;
  border: 0;
}
legend {
  padding: 0;
}
.languages {
  display: flex;
  gap: 4px;
  padding: 4px;
  border-radius: 22px;
  background: var(--mg-bg-hover);
}
label {
  position: relative;
  flex: 1;
  cursor: pointer;
}
input {
  position: absolute;
  opacity: 0;
  width: 1px;
  height: 1px;
}
span {
  display: block;
  padding: 8px;
  border-radius: 18px;
  color: var(--mg-text-secondary);
  font-size: 13px;
  line-height: 20px;
  text-align: center;
}
label:hover span {
  color: var(--mg-text-primary);
}
input:checked + span {
  background: var(--mg-bg-elevated);
  color: var(--mg-text-primary);
  font-weight: 500;
  box-shadow: 0 1px 4px var(--mg-border);
}
input:focus-visible + span {
  outline: 2px solid var(--mg-brand);
}
</style>
