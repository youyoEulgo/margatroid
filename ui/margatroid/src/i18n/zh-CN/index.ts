import shell from './shell';
import components from './components';
import driver from './driver';
import advanced from './advanced';
import core from './core';
import transcript from './transcript';

export default {
  ...shell,
  ...components,
  ...driver,
  ...advanced,
  ...core,
  ...transcript,
  Language: '语言',
  'Margatroid · Agent workspace': 'Margatroid · Agent 工作区',
  'Margatroid Driver UI': 'Margatroid Driver',
  'Margatroid Subagent UI': 'Margatroid Subagent',
};
