import { promptBox } from './play-prompt.js';
import { h } from '../core/dom.js';
import { fmtPercent } from '../core/format.js';
import { t } from '../core/i18n.js';
import { invitationLink } from '../core/invitations.js';
import { room } from '../core/room.js';
import { account } from '../core/store.js';
import { cardTitle, copyButton } from './components.js';

const number = () => account.value?.me?.invite_number;
const link = (path) => invitationLink(room.web_url || location.href, path, number());

export function inviteButton(path) {
  return copyButton(() => link(path), t('invite.link'), { iconOnly: true, size: 'sm' });
}

export function invitePanel() {
  const id = number();
  if (!id) return null;
  const rates = room.invitations;
  return h('section', { class: 'card invitation' },
    cardTitle('share', t('invite.title', { number: id })),
    rates && (rates.inviter_bps || rates.friend_bps) ? h('p', { class: 'muted' },
      t('invite.split', { inviter: fmtPercent(rates.inviter_bps / 10000), friend: fmtPercent(rates.friend_bps / 10000) })) : null,
    promptBox({ invitation: id, label: t('invite.prompt') }),
    copyButton(link('/profile'), t('invite.link'), { block: true, variant: 'secondary', collapse: false }),
  );
}
