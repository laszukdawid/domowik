import 'package:flutter/material.dart';

import 'account.dart';
import 'editor_shell.dart';

/// The header's account control, shown only when a server is configured.
/// Signed out it signs in; signed in it names the account and opens a menu
/// with its plans on the server and sign-out. The session lasts until
/// sign-out or the app closes.
class AccountButton extends StatefulWidget {
  const AccountButton({
    super.key,
    required this.client,
    this.onSessionChanged,
    this.beforeSignIn,
    this.onSignOut,
    this.restoreOnInit = true,
    this.compact,
  });

  final AccountClient client;
  final ValueChanged<AccountSession?>? onSessionChanged;
  final Future<bool> Function()? beforeSignIn;

  /// When supplied, owns confirmation, lease release and sign-out as one
  /// editor workflow. Returning false leaves this control signed in.
  final Future<bool> Function(AccountSession session)? onSignOut;

  /// Whether [AccountClient.restore] runs automatically on startup. False when
  /// the page was opened in local-only mode (`?local=1`) or returned from a
  /// failed sign-in callback (`?auth_error=<code>`).
  final bool restoreOnInit;

  /// When `true`, renders an icon-only / avatar-only control for compact mobile
  /// headers while preserving the sign-in workflow and account menu. Defaults
  /// to [EditorCompactScope.of] when omitted.
  final bool? compact;

  @override
  State<AccountButton> createState() => _AccountButtonState();
}

class _AccountButtonState extends State<AccountButton> {
  AccountSession? _session;
  AccountProfile? _profile;
  String? _profileError;
  bool _busy = true;

  @override
  void initState() {
    super.initState();
    if (!widget.restoreOnInit) {
      _busy = false;
      Future<void>.microtask(() {
        if (mounted) widget.onSessionChanged?.call(null);
      });
      return;
    }
    widget.client
        .restore()
        .then<AccountSession?>((session) => session, onError: (_) => null)
        .then((session) {
          if (mounted) {
            setState(() {
              _session = session;
              _busy = false;
            });
            widget.onSessionChanged?.call(session);
            _loadProfile();
          }
        });
  }

  /// Reads the account and its plans; a failure leaves sign-out available.
  Future<void> _loadProfile() async {
    final session = _session;
    if (session == null) return;
    try {
      final profile = await widget.client.profile(session);
      if (mounted && identical(_session, session)) {
        setState(() {
          _profile = profile;
          _profileError = null;
        });
      }
    } on AccountException catch (error) {
      if (mounted && identical(_session, session)) {
        setState(() => _profileError = error.message);
      }
    }
  }

  Future<void> _signIn() async {
    setState(() => _busy = true);
    try {
      if (widget.beforeSignIn != null && !await widget.beforeSignIn!()) {
        return;
      }
      final signedIn = await widget.client.signIn();
      if (mounted) {
        setState(() => _session = signedIn);
        widget.onSessionChanged?.call(signedIn);
      } else if (signedIn != null) {
        // The server changed while signing in: nobody holds this session.
        widget.client.signOut(signedIn).ignore();
      }
    } on AccountException catch (error) {
      _report(error);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
    // In the background, so a slow server never holds up sign-out.
    _loadProfile();
  }

  Future<void> _signOut() async {
    final session = _session;
    if (session == null) return;
    setState(() => _busy = true);
    try {
      // Forgotten only once the server has ended it, so a failed sign-out
      // can be retried.
      final signedOut = widget.onSignOut == null
          ? await _defaultSignOut(session)
          : await widget.onSignOut!(session);
      if (!signedOut) return;
      if (mounted) {
        setState(() {
          _session = null;
          _profile = null;
          _profileError = null;
        });
        widget.onSessionChanged?.call(null);
      }
    } on AccountException catch (error) {
      _report(error);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<bool> _defaultSignOut(AccountSession session) async {
    await widget.client.signOut(session);
    return true;
  }

  void _report(AccountException error) {
    if (mounted) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(error.message)));
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final isCompact = widget.compact ?? EditorCompactScope.of(context);
    if (_busy || _session == null) {
      if (isCompact) {
        return IconButton(
          key: const ValueKey('account'),
          onPressed: _busy ? null : _signIn,
          tooltip: _busy ? 'Working…' : 'Sign in',
          visualDensity: VisualDensity.compact,
          constraints: const BoxConstraints.tightFor(width: 32, height: 32),
          padding: EdgeInsets.zero,
          icon: Icon(
            Icons.account_circle_outlined,
            size: 20,
            color: colors.onSurfaceVariant,
          ),
        );
      }
      return TextButton.icon(
        key: const ValueKey('account'),
        onPressed: _busy ? null : _signIn,
        icon: const Icon(Icons.account_circle_outlined),
        label: Text(_busy ? 'Working…' : 'Sign in'),
      );
    }
    return MenuAnchor(
      menuChildren: [
        _AccountDetails(
          server: widget.client.server,
          profile: _profile,
          error: _profileError,
        ),
        const Divider(height: 1),
        MenuItemButton(
          key: const ValueKey('sign-out'),
          leadingIcon: const Icon(Icons.logout),
          onPressed: _signOut,
          child: const Text('Sign out'),
        ),
      ],
      builder: (context, controller, _) {
        void toggleMenu() {
          if (controller.isOpen) {
            controller.close();
          } else {
            controller.open();
            _loadProfile();
          }
        }

        if (isCompact) {
          return IconButton(
            key: const ValueKey('account'),
            onPressed: toggleMenu,
            tooltip: _profile?.email ?? 'Account',
            visualDensity: VisualDensity.compact,
            constraints: const BoxConstraints.tightFor(width: 32, height: 32),
            padding: EdgeInsets.zero,
            icon: _AccountAvatar(email: _profile?.email),
          );
        }
        return TextButton.icon(
          key: const ValueKey('account'),
          onPressed: toggleMenu,
          icon: _AccountAvatar(email: _profile?.email),
          label: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 180),
            child: Text(
              _profile?.email ?? 'Signed in',
              overflow: TextOverflow.ellipsis,
            ),
          ),
        );
      },
    );
  }
}

/// Compact avatar badge shown for a signed-in account in the top-right header.
class _AccountAvatar extends StatelessWidget {
  const _AccountAvatar({required this.email});

  final String? email;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final trimmed = email?.trim() ?? '';
    return CircleAvatar(
      radius: 12,
      backgroundColor: colors.primaryContainer,
      foregroundColor: colors.onPrimaryContainer,
      child: trimmed.isEmpty
          ? const Icon(Icons.person, size: 15)
          : Text(
              trimmed[0].toUpperCase(),
              style: const TextStyle(fontSize: 12, fontWeight: FontWeight.w700),
            ),
    );
  }
}

/// The menu's account summary: who is signed in, where, and their plans.
class _AccountDetails extends StatelessWidget {
  const _AccountDetails({
    required this.server,
    required this.profile,
    required this.error,
  });

  final ServerEndpoint server;
  final AccountProfile? profile;
  final String? error;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(
      color: theme.colorScheme.onSurfaceVariant,
    );
    final profile = this.profile;
    final plans = profile?.plans ?? const <HostedPlan>[];
    final limit = profile?.planLimit;
    return ConstrainedBox(
      constraints: const BoxConstraints(minWidth: 240, maxWidth: 320),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              profile?.email ?? 'Signed in',
              key: const ValueKey('account-email'),
              style: theme.textTheme.titleSmall,
              overflow: TextOverflow.ellipsis,
            ),
            Text(
              'on ${server.origin.host}',
              style: muted,
              overflow: TextOverflow.ellipsis,
            ),
            if (error != null) ...[
              const SizedBox(height: 12),
              Text(
                'Could not load account details: $error',
                style: muted?.copyWith(color: theme.colorScheme.error),
              ),
            ] else if (profile != null) ...[
              const SizedBox(height: 12),
              Text(
                limit == null
                    ? _count(plans.length, 'plan')
                    : '${plans.length} of ${_count(limit, 'plan')}',
                key: const ValueKey('account-plan-usage'),
                style: theme.textTheme.labelMedium,
              ),
            ],
          ],
        ),
      ),
    );
  }

  static String _count(int n, String noun) => '$n $noun${n == 1 ? '' : 's'}';
}
