// Fake server answers for the accessibility checks: a little of everything, so
// screens are checked with data on them and not only their empty states.
import { ME } from '#lib/test-fetch.ts';
import everyComponent from '#lib/view/samples/every-component.json';

const person = (id: string, name: string) => ({ id, name });

const task = (over: Record<string, unknown>) => ({
	state: 'open',
	due: '2000-01-01',
	recurrence: null,
	severity: 'info',
	data_class: 'personal',
	source: 'core',
	assignee: person('m_ana', 'Ana'),
	approver: null,
	requester: null,
	mine: true,
	can_complete: true,
	can_approve: false,
	can_answer: false,
	can_edit: false,
	...over
});

const TASKS = [
	task({ id: 'tsk_1', title: 'Water plants' }),
	task({ id: 'tsk_2', title: 'Pay the rent', severity: 'urgent', data_class: 'sensitive', due: '2999-01-01' }),
	task({
		id: 'tsk_3',
		title: 'Clean room',
		state: 'awaiting_approval',
		mine: false,
		assignee: person('m_kit', 'Kit'),
		approver: person('m_ana', 'Ana'),
		can_complete: false,
		can_approve: true
	}),
	task({
		id: 'tsk_4',
		title: 'Walk the dog',
		requester: person('m_ben', 'Ben'),
		can_answer: true,
		severity: 'action_needed',
		due: null
	})
];

const section = {
	title: 'Workouts',
	highlights: ['Ran four times'],
	numbers: [{ label: 'Sessions', value: '4' }],
	next_steps: ['Book a long run']
};

const feedItem = (over: Record<string, unknown>, extra: Record<string, unknown> = {}) => ({
	item: { reactions: [], at: '2027-01-04T05:00:00+00:00', ...over },
	from_name: 'Ben',
	to_name: 'The family',
	plugin_name: 'Typing',
	cheered_by_me: false,
	can_decide: false,
	...extra
});

const sharingEntry = (id: string, name: string, kind: string, extra = {}) => ({
	id,
	name,
	family: 'f',
	kind,
	on: true,
	grants: [],
	people: [],
	...extra
});

const member = (id: string, name: string, role: string, extra = {}) => ({
	id,
	name,
	role,
	mode: 'standard',
	birth_year: null,
	generation: null,
	email: `${name.toLowerCase()}@example.org`,
	guardians: [],
	households: ['h_home'],
	pin: { allowed: false, set: false, locked: false },
	...extra
});

const MEMBERS = [
	member('m_ana', 'Ana', 'admin'),
	member('m_nan', 'Nan', 'adult'),
	member('m_kit', 'Kit', 'child', {
		mode: 'kid',
		email: null,
		guardians: ['m_ana'],
		pin: { allowed: true, set: true, locked: true }
	})
];

const prefs = {
	channels: { info: [], action_needed: ['push', 'email'], urgent: ['push', 'email'] },
	quiet_hours: { enabled: true, start: '22:00', end: '07:00', urgent_breaks_through: false },
	digest: { enabled: false, time: '08:00' }
};

const notification = (over: Record<string, unknown>) => ({
	severity: 'info',
	body: '',
	data_class: 'personal',
	source: 'core',
	link: null,
	read: false,
	archived: false,
	created_at: '2026-12-07T09:00:00-08:00',
	...over
});

const PLUGIN_INFO = {
	id: 'template',
	name: 'Notes',
	version: '0.1.0',
	family: 'examples',
	scope: 'member',
	description: 'Short notes.',
	views: [{ id: 'home', title: 'Notes' }]
};

const PLUGIN_ADMIN = [
	{
		id: 'template',
		name: 'Notes',
		live_version: '0.1.0',
		state: 'active',
		versions: [
			{ version: '0.1.0', state: 'active', contract: '0.1', installed_at: '2027-01-01T09:00:00Z' },
			{
				version: '0.2.0',
				state: 'pending_approval',
				contract: '0.1',
				installed_at: '2027-01-02T09:00:00Z',
				new_permissions: ['service:store']
			}
		]
	}
];

const SYSTEM = {
	now: '2027-01-04T09:00:00Z',
	suspension_rule: { failures: 5, window_minutes: 10 },
	plugins: [
		{
			id: 'notes',
			name: 'Notes',
			state: 'suspended',
			live_version: '0.1.0',
			failures_recent: 5,
			can_roll_back: true,
			suspended_at: '2027-01-04T08:50:00Z',
			last_error: 'plugin call timed out'
		},
		{ id: 'trips', name: 'Trips', state: 'pending_approval', live_version: null, failures_recent: 0, can_roll_back: false },
		{ id: 'home', name: 'Home', state: 'active', live_version: '0.1.0', failures_recent: 0, can_roll_back: true }
	],
	bus: { queued: 2, dead_letters: 1 },
	backup: { state: 'ok', last_at: '2027-01-03T02:00:00Z', size_bytes: 12_400_000 },
	drive_backup: { state: 'not_connected', last_ok_at: null, last_failure_at: null, failure: null },
	disk: { free_bytes: 52_000_000_000, total_bytes: 500_000_000_000 },
	database: { size_bytes: 3_400_000 },
	ai_spend: { state: 'not_configured' },
	local_model: { state: 'not_configured' },
	speech: { state: 'not_configured' }
};

const BUDGET = {
	month: '2027-01',
	state: 'ok',
	percent: 30,
	caps: { family_usd: 20, research_usd: 8, research_daily_limit: 10, plugins: { gifts: 5 } },
	defaults: { family_usd: 20, research_usd: 8, research_daily_limit: 10 },
	spent: {
		total_usd: 6,
		research_usd: 1.5,
		by_plugin: [{ plugin: 'gifts', calls: 3, usd: 4.5, research_usd: 1.5 }]
	},
	pricing: {
		state: 'reviewed',
		reviewer: 'Pat',
		reviewed_on: '2027-01-02',
		checked_on: '2026-12-08',
		sources: ['https://platform.claude.com/docs/en/about-claude/pricing'],
		models: ['anthropic/claude-haiku-5-5']
	},
	steps: [{ step: 'cloud', model: 'claude-haiku-5-5', priced: true }],
	hosted: { available: true, reason: null },
	cache_entries: 2
};

const google = {
	available: true,
	can_connect: true,
	features: [
		{ name: 'calendar', connected: true, broken: false },
		{ name: 'tasks', connected: false, broken: true }
	],
	last_synced_at: '2027-01-04T08:00:00Z',
	retrying: false,
	drive: { connected: false, mine: false, broken: false, last_ok_at: null, last_failure_at: null, failure: null }
};

export const HUB_PAGE = {
	display: { id: 'hub_1', name: 'Kitchen' },
	household: { id: 'h_home', name: 'Home' },
	now: '2027-01-04T09:00:00-08:00',
	timezone: 'America/Los_Angeles',
	tasks: [
		{ title: 'Buy milk', due: '2027-01-04', severity: 'info', assignee: 'Mom' },
		{ title: 'Call the plumber', due: null, severity: 'urgent', assignee: 'Dad' }
	],
	cards: [
		{
			plugin: 'home',
			name: 'Home upkeep',
			subject: 'h_home',
			subject_name: 'Home',
			card: { status: 'attention', headline: '2 open jobs' }
		},
		{
			plugin: 'workouts',
			name: 'Workouts',
			subject: 'm_ben',
			subject_name: 'Ben',
			card: { status: 'ok', headline: 'On track', metrics: [{ label: 'This week', value: '3 of 4' }] }
		}
	]
};

export const SCREEN_RESPONSE = {
	plugin: 'template',
	version: '0.1.0',
	subject: 'm_ana',
	level: 'full',
	screen: everyComponent
};

const familyCard = (subject: string, name: string, plugin: string, level: string, headline: string) => ({
	subject,
	subject_kind: subject.startsWith('h_') ? 'household' : 'member',
	subject_name: name,
	plugin,
	plugin_name: plugin === 'workouts' ? 'Workouts' : 'Home care',
	family: 'f',
	level,
	summary: { status: 'ok', headline, metrics: [{ label: 'This week', value: '3 of 4' }] }
});

export const ROUTES: Record<string, { status?: number; body: unknown }> = {
	'GET /api/me': ME,
	'GET /api/plugins': { body: { plugins: [PLUGIN_INFO] } },
	'GET /api/plugins/template/view/home': { body: SCREEN_RESPONSE },
	'GET /api/plugins/template/view/home/feedback': { body: { can_leave: true, owner: false, names: { m_ben: 'Ben' }, items: [{ id: 'fb_1', plugin: 'template', view: 'home', subject: 'm_ana', from: 'm_ben', kind: 'comment', text: 'Looks good', at: '2027-01-04T05:00:00+00:00' }] } },
	'GET /api/tasks/today': {
		body: { today: [TASKS[0], TASKS[1]], approvals: [TASKS[2]], requests: [TASKS[3]], done_today: 1, streak_days: 4 }
	},
	'GET /api/tasks': { body: { tasks: TASKS } },
	'GET /api/notifications': {
		body: {
			items: [
				notification({ id: 'ntf_1', title: 'Rent due', body: 'Account is low', data_class: 'sensitive', severity: 'urgent' }),
				notification({ id: 'ntf_2', title: 'Pick up Sam', read: true, severity: 'action_needed' }),
				notification({ id: 'ntf_3', title: 'Reviews are ready', link: { app: '/reviews' } })
			]
		}
	},
	'GET /api/notifications/preferences': {
		body: { preferences: prefs, channels: { email: true, push: true }, has_email_address: true }
	},
	'GET /api/notifications/push': { body: { public_key: null, devices: [{ id: 'psh_1', label: 'Phone', created_at: '2026-12-01T10:00:00Z' }] } },
	'GET /api/family': {
		body: {
			cards: [
				familyCard('m_ben', 'Ben', 'workouts', 'summary', 'On track'),
				familyCard('m_ben', 'Ben', 'home-care', 'full', 'All good'),
				familyCard('h_home', 'Home', 'home-care', 'summary', 'Fine')
			]
		}
	},
	'GET /api/feed': {
		body: {
			entries: [
				feedItem({ id: 'fd_1', kind: 'milestone', from: 'm_ben', to: 'family', plugin: 'typing', text: 'Typing milestone' }),
				feedItem(
					{ id: 'fd_2', kind: 'ask_to_see', from: 'm_cy', to: 'm_ana', plugin: 'typing', text: 'Asked to see Typing.', level: 'full', state: 'pending' },
					{ from_name: 'Cy', to_name: 'Ana', can_decide: true }
				),
				feedItem(
					{ id: 'fd_3', kind: 'note', from: 'm_cy', to: 'm_ana', text: 'Well done', reactions: [{ by: 'm_ben', kind: 'cheer' }] },
					{ from_name: 'Cy', to_name: 'Ana', plugin_name: null }
				)
			],
			next_before: 'x'
		}
	},
	'GET /api/feed/people': {
		body: {
			members: [person('m_ben', 'Ben'), person('m_cy', 'Cy')],
			households: [person('h_home', 'Home')]
		}
	},
	'GET /api/feed/discovery': {
		body: {
			plugins: [
				{
					id: 'typing',
					name: 'Typing',
					family: 'growth',
					description: 'Practice typing',
					on: true,
					discoverable: true,
					users: [person('m_ben', 'Ben')]
				}
			]
		}
	},
	'GET /api/reviews/periods': {
		body: {
			periods: {
				month: [{ id: '2026-12', label: 'December 2026' }],
				quarter: [{ id: '2026-Q4', label: 'Q4 2026' }],
				year: [{ id: '2026', label: '2026' }]
			},
			subjects: [
				{ id: 'm_ana', name: 'Ana', kind: 'self' },
				{ id: 'm_ben', name: 'Ben', kind: 'member' },
				{ id: 'family', name: 'Family', kind: 'family' }
			]
		}
	},
	'GET /api/reviews': {
		body: {
			period: '2026-12',
			label: 'December 2026',
			subject: 'm_ana',
			subject_name: 'Ana',
			entries: [
				{
					subject: 'm_ana',
					subject_kind: 'member',
					subject_name: 'Ana',
					plugin: 'workouts',
					plugin_name: 'Workouts',
					family: 'growth',
					level: 'full',
					section
				},
				{
					subject: 'm_ben',
					subject_kind: 'member',
					subject_name: 'Ben',
					plugin: 'home-care',
					plugin_name: 'Home care',
					family: 'general',
					level: 'summary',
					summary: { status: 'ok', headline: 'All tidy' }
				}
			]
		}
	},
	'GET /api/sharing': {
		body: {
			audiences: [
				{ audience: 'm_ana', name: 'Ana', kind: 'member' },
				{ audience: 'm_ben', name: 'Ben', kind: 'member' },
				{ audience: 'h_home', name: 'Home', kind: 'household' }
			],
			subjects: [
				{
					id: 'm_ana',
					kind: 'member',
					name: 'Ana',
					relation: 'self',
					plugins: [
						sharingEntry('budget', 'Budget', 'money', {
							grants: [{ audience: 'm_ben', level: 'summary', set_at: '2026-12-01T10:00:00+00:00' }],
							people: [
								{ id: 'm_ben', name: 'Ben', level: 'summary', why: 'grant', status_words_only: false },
								{ id: 'm_kit', name: 'Kit', level: 'private', why: 'default', status_words_only: true }
							]
						}),
						sharingEntry('notes', 'Notes', 'general', { on: false })
					]
				},
				{
					id: 'h_home',
					kind: 'household',
					name: 'Home',
					relation: 'household',
					plugins: [sharingEntry('home-care', 'Home care', 'general')]
				}
			]
		}
	},
	'GET /api/audit': {
		body: {
			subject: 'm_ana',
			next_before: 7,
			entries: [
				{
					id: 8,
					at: '2026-12-05T09:00:00+00:00',
					actor: person('m_ben', 'Ben'),
					action: 'view',
					via: 'guardian',
					plugin: 'template',
					detail: 'main'
				}
			]
		}
	},
	'GET /api/admin/system': { body: SYSTEM },
	'GET /api/admin/dead-letters': {
		body: {
			dead_letters: [
				{
					event: 'evt_1',
					topic: 'note.added',
					plugin: 'notes',
					owner_kind: 'member',
					died_at: '2027-01-04T08:00:00Z',
					attempts: 5,
					error: 'plugin call timed out'
				}
			]
		}
	},
	'GET /api/admin/ai/budget': { body: BUDGET },
	'GET /api/admin/plugins': { body: { plugins: PLUGIN_ADMIN } },
	'GET /api/admin/availability': {
		body: { plugins: [{ id: 'template', name: 'Notes', family: 'examples', description: 'd', available: true }] }
	},
	'GET /api/enablement': {
		body: {
			subjects: [
				{
					id: 'm_ana',
					kind: 'member',
					name: 'Ana',
					relation: 'self',
					can_change: true,
					plugins: [{ id: 'notes', name: 'Notes', family: 'x', description: 'd', on: true }]
				},
				{
					id: 'h_home',
					kind: 'household',
					name: 'Home',
					relation: 'household',
					can_change: true,
					plugins: [{ id: 'home-care', name: 'Home care', family: 'x', description: 'd', on: false }]
				}
			]
		}
	},
	'GET /api/members': { body: { members: MEMBERS } },
	'GET /api/households': {
		body: {
			households: [{ id: 'h_home', name: 'Home', members: MEMBERS.map((m) => ({ id: m.id, name: m.name, role: m.role })) }]
		}
	},
	'GET /api/devices': {
		body: {
			devices: [
				{
					id: 'dev_1',
					name: 'Kitchen tablet',
					kind: 'shared',
					member_id: null,
					created_at: '2026-12-01T10:00:00Z',
					last_seen_at: '2026-12-07T10:00:00Z',
					revoked_at: null,
					current: true
				}
			]
		}
	},
	'GET /api/delegates': {
		body: {
			given: [{ id: 'dlg_1', plugin: 'template', delegate: person('m_nan', 'Nan'), created_at: '2026-12-01T10:00:00Z' }],
			received: [],
			adults: [person('m_nan', 'Nan')]
		}
	},
	'GET /api/hub/displays': {
		body: {
			displays: [
				{
					id: 'hub_1',
					name: 'Kitchen',
					household: person('h_home', 'Home'),
					created_at: '2026-12-01T10:00:00Z',
					last_seen_at: null,
					revoked_at: null,
					enrolled: false
				}
			]
		}
	},
	'GET /api/google': { body: google },
	'GET /api/pin/profiles': {
		body: {
			device: { name: 'Kitchen', kind: 'shared' },
			profiles: [
				{ id: 'm_kit', name: 'Kit', locked: false },
				{ id: 'm_lou', name: 'Lou', locked: true }
			]
		}
	},
	'GET /api/hub': { body: HUB_PAGE }
};
