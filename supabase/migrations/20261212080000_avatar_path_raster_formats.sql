-- Allow PNG/JPEG avatar objects when the WebView cannot encode WebP
-- (WKWebView falls back to PNG for canvas.toBlob("image/webp")).

alter table public.user_profiles
  drop constraint if exists user_profiles_check;

alter table public.user_profiles
  add constraint user_profiles_avatar_path_check
  check (
    avatar_path is null
    or (
      split_part(avatar_path, '/', 1) = id::text
      and avatar_path ~ '^[0-9a-f-]{36}/[0-9a-f-]{36}\.(webp|png|jpg)$'
    )
  );

create or replace function public.set_my_avatar(
  target_avatar_path text,
  expected_avatar_version bigint
)
returns public.user_profiles
language plpgsql
security definer
set search_path = ''
as $$
declare
  caller_id uuid := (select auth.uid());
  profile public.user_profiles;
begin
  if caller_id is null
    or expected_avatar_version < 0
    or (
      target_avatar_path is not null
      and (
        split_part(target_avatar_path, '/', 1) <> caller_id::text
        or target_avatar_path !~ '^[0-9a-f-]{36}/[0-9a-f-]{36}\.(webp|png|jpg)$'
      )
    )
  then
    raise exception 'invalid avatar update' using errcode = '22023';
  end if;

  update public.user_profiles
  set avatar_path = target_avatar_path,
      avatar_version = avatar_version + 1,
      updated_at = now()
  where id = caller_id
    and avatar_version = expected_avatar_version
  returning * into profile;

  if profile.id is null then
    raise exception 'avatar revision conflict' using errcode = '40001';
  end if;
  return profile;
end;
$$;

revoke all on function public.set_my_avatar(text, bigint) from public, anon;
grant execute on function public.set_my_avatar(text, bigint) to authenticated;
